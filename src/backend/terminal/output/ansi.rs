//! VT rendition changes for the Unix presenter.
use std::io::{self, Write};
use std::sync::LazyLock;

use crate::render::buffer::Cell;
use crate::render::style::{Color, Modifier};
use lipan_render::sgr::append_components;
pub(super) use lipan_render::sgr::{move_to, rgb_prefix, set_modifiers};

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
        out.write_all(&bytes[..=prefix])?;
        return lipan_render::sgr::repeat_last(out, (bytes.len() - prefix - 1) as u16);
    }
    out.write_all(bytes)
}
