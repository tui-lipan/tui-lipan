//! VT rendition changes for the Unix presenter.
use std::io::{self, Write};
use std::sync::LazyLock;

use crate::render::buffer::Cell;
use crate::render::style::{Color, Modifier};
use crate::style::ansi::{append_components, modifier_sequences};

pub(super) fn set_modifiers(out: &mut impl Write, old: Modifier, new: Modifier) -> io::Result<()> {
    let removed = old - new;
    let mut added = new - old;
    // SGR 22 cancels both bold and dim, and SGR 25 cancels both blink modes.
    // Reapply the surviving member of either pair after clearing it.
    for (group, off) in [
        (Modifier::BOLD | Modifier::DIM, "\x1b[22m"),
        (Modifier::ITALIC, "\x1b[23m"),
        (Modifier::UNDERLINED, "\x1b[24m"),
        (Modifier::SLOW_BLINK | Modifier::RAPID_BLINK, "\x1b[25m"),
        (Modifier::REVERSED, "\x1b[27m"),
        (Modifier::HIDDEN, "\x1b[28m"),
        (Modifier::CROSSED_OUT, "\x1b[29m"),
    ] {
        if removed.intersects(group) {
            out.write_all(off.as_bytes())?;
            added |= new & group;
        }
    }
    for sequence in modifier_sequences(added) {
        out.write_all(sequence.as_bytes())?;
    }
    Ok(())
}

pub(super) static NO_COLOR: LazyLock<bool> =
    LazyLock::new(|| std::env::var("NO_COLOR").is_ok_and(|s| !s.is_empty()));

// The first digit selects foreground, background or underline. Keep named
// colors in indexed form on the wire, including slots zero through fifteen.
#[inline]
fn append_color(dst: &mut [u8], channel: u8, color: Color) -> usize {
    dst[0] = channel;
    dst[1..4].copy_from_slice(b"8;5");
    let index = match color {
        Color::Reset => {
            dst[1] = b'9';
            return 2;
        }
        Color::Rgb(r, g, b) => {
            dst[3] = b'2';
            return 4 + append_components(&mut dst[4..], [r, g, b]);
        }
        Color::Indexed(index) => index,
        named => crate::style::Color::from(named)
            .ansi_slot()
            .unwrap_or_default() as u8,
    };
    4 + append_components(&mut dst[4..], [index])
}

// Keep the formatter outside the per-cell loop for plain runs. A single
// write holds up to two true-color parameters and their separators.
#[inline(never)]
pub(super) fn set_colors(
    out: &mut impl Write,
    old: (Color, Color),
    new: (Color, Color),
) -> io::Result<()> {
    let fg = old.0 != new.0;
    let bg = old.1 != new.1;
    if !fg && !bg {
        return Ok(());
    }
    if *NO_COLOR {
        // Preserve the empty SGR parameters of the console adapter.
        return out.write_all(if fg && bg { b"\x1b[;m" } else { b"\x1b[m" });
    }
    let mut bytes = *b"\x1b[38;2;255;255;255;48;2;255;255;255m";
    let mut len = 2;
    if fg {
        len += append_color(&mut bytes[len..], b'3', new.0);
    }
    if fg && bg {
        bytes[len] = b';';
        len += 1;
    }
    if bg {
        len += append_color(&mut bytes[len..], b'4', new.1);
    }
    bytes[len] = b'm';
    out.write_all(&bytes[..=len])
}

fn one_color(out: &mut impl Write, channel: u8, color: Color) -> io::Result<()> {
    if *NO_COLOR {
        return out.write_all(b"\x1b[m");
    }
    let mut bytes = *b"\x1b[38;2;255;255;255m";
    let len = 2 + append_color(&mut bytes[2..], channel, color);
    bytes[len] = b'm';
    out.write_all(&bytes[..=len])
}

pub(super) fn set_underline(out: &mut impl Write, color: Color) -> io::Result<()> {
    one_color(out, b'5', color)
}

pub(crate) fn write_exit_cell(out: &mut impl Write, cell: &Cell) -> io::Result<()> {
    one_color(out, b'4', cell.bg)?;
    one_color(out, b'3', cell.fg)?;
    set_underline(out, cell.terminal_underline_color())?;
    set_modifiers(out, Modifier::empty(), cell.modifier)?;
    out.write_all(cell.symbol().as_bytes())?;
    if cell.modifier.is_empty() {
        one_color(out, b'4', Color::Reset)?;
        one_color(out, b'3', Color::Reset)
    } else {
        out.write_all(b"\x1b[0m")
    }
}

pub(crate) fn reset_style(out: &mut impl Write) -> io::Result<()> {
    out.write_all(if *NO_COLOR {
        b"\x1b[m\x1b[m\x1b[m\x1b[0m"
    } else {
        b"\x1b[39m\x1b[49m\x1b[59m\x1b[0m"
    })
}

// Write back to front so a cursor or repeat command takes one write.
fn number(dst: &mut [u8], mut n: u32) -> usize {
    let mut i = dst.len();
    loop {
        i -= 1;
        dst[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return i;
        }
    }
}

#[inline(never)]
pub(super) fn move_to(
    out: &mut impl Write,
    x: u16,
    y: u16,
    from: Option<(u16, u16)>,
) -> io::Result<()> {
    let mut seq = *b"\x1b[65536;65536H";
    let mut i = seq.len() - 1;
    if let Some((col, row)) = from {
        if row == y && col < x {
            seq[i] = b'C';
            let gap = x - col;
            if gap > 1 {
                i = number(&mut seq[..i], u32::from(gap));
            }
            seq[i - 2..i].copy_from_slice(b"\x1b[");
            return out.write_all(&seq[i - 2..]);
        }
        if x == 0 && row.checked_add(1) == Some(y) {
            return out.write_all(b"\x1b[E");
        }
    }
    if x > 0 {
        i = number(&mut seq[..i], u32::from(x) + 1) - 1;
        seq[i] = b';';
    }
    i = number(&mut seq[..i], u32::from(y) + 1) - 2;
    seq[i..i + 2].copy_from_slice(b"\x1b[");
    out.write_all(&seq[i..])
}

// Generic xterm and multiplexer names do not guarantee REP support.
// Only check the host once, and only for compressible printable ASCII.
#[inline(never)]
pub(super) fn repeat(out: &mut impl Write, bytes: &[u8], prefix: usize) -> io::Result<()> {
    static REP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *REP.get_or_init(|| {
        matches!(
            std::env::var("TERM").as_deref(),
            Ok("xterm-kitty" | "xterm-ghostty" | "alacritty" | "alacritty-direct")
        )
    }) && bytes[prefix..].iter().all(|b| *b == bytes[prefix])
    {
        let mut seq = *b"\x1b[511b";
        let i = number(&mut seq[..5], (bytes.len() - prefix - 1) as u32) - 2;
        seq[i..i + 2].copy_from_slice(b"\x1b[");
        out.write_all(&bytes[..=prefix])?;
        return out.write_all(&seq[i..]);
    }
    out.write_all(bytes)
}

// Emit a foreground gradient with its text when no underline change intervenes.
#[inline]
pub(super) fn rgb_prefix(
    bytes: &mut [u8],
    old: (Color, Color),
    new: (Color, Color),
) -> Option<usize> {
    if old.1 == new.1
        && let Color::Rgb(r, g, b) = new.0
        && !*NO_COLOR
    {
        bytes[..6].copy_from_slice(b"\x1b[38;2");
        let end = 6 + append_components(&mut bytes[6..], [r, g, b]);
        bytes[end] = b'm';
        Some(end + 1)
    } else {
        None
    }
}
