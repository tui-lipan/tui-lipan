//! Commands that may need console APIs on Windows. The Unix presenter only writes VT.
use std::io::{self, Write};

pub(crate) use platform::*;

/// Keep the opener in the frame buffer. Flushing it alone wakes the
/// terminal before there are any cells to process.
pub(crate) fn queue_sync_start(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x1b[?2026h")
}

/// A literal VT sequence, including on hosts where the console has no equivalent.
pub(crate) fn send(out: &mut impl Write, sequence: &str) -> io::Result<()> {
    out.write_all(sequence.as_bytes())?;
    out.flush()
}

#[cfg(unix)]
mod platform {
    use super::*;
    pub(crate) use crate::backend::unix_input::tty::{
        disable_raw_mode, enable_raw_mode, host_window_size as window_size, size,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ClearType {
        All,
        FromCursorDown,
    }

    pub(crate) fn clear(out: &mut impl Write, region: ClearType) -> io::Result<()> {
        out.write_all(match region {
            ClearType::All => b"\x1b[2J",
            ClearType::FromCursorDown => b"\x1b[J",
        })
    }

    pub(crate) fn move_to(out: &mut impl Write, x: u16, y: u16) -> io::Result<()> {
        write!(out, "\x1b[{};{}H", u32::from(y) + 1, u32::from(x) + 1)
    }

    pub(crate) fn move_to_column(out: &mut impl Write, x: u16) -> io::Result<()> {
        write!(out, "\x1b[{}G", u32::from(x) + 1)
    }

    pub(crate) const SHOW: &str = "\x1b[?25h";
    pub(crate) const HIDE: &str = "\x1b[?25l";
    pub(crate) const ENTER: &str = "\x1b[?1049h";
    pub(crate) const LEAVE: &str = "\x1b[?1049l";
    pub(crate) const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1015h\x1b[?1006h";
    pub(crate) const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
    pub(crate) const FOCUS_ON: &str = "\x1b[?1004h";
    pub(crate) const FOCUS_OFF: &str = "\x1b[?1004l";
    pub(crate) const PASTE_ON: &str = "\x1b[?2004h";
    pub(crate) const PASTE_OFF: &str = "\x1b[?2004l";
    pub(crate) const POP_KEYBOARD: &str = "\x1b[<1u";

    pub(crate) fn push_keyboard(flags: u8) -> String {
        format!("\x1b[>{flags}u")
    }

    // DECSCUSR values in protocol order.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum CursorStyle {
        DefaultUserShape = 0,
        BlinkingBlock = 1,
        SteadyBlock = 2,
        BlinkingUnderScore = 3,
        SteadyUnderScore = 4,
        BlinkingBar = 5,
        SteadyBar = 6,
    }

    pub(crate) fn set_cursor_style(out: &mut impl Write, style: CursorStyle) -> io::Result<()> {
        write!(out, "\x1b[{} q", style as u8)?;
        out.flush()
    }

    pub(crate) fn queue(out: &mut impl Write, command: impl AsRef<str>) -> io::Result<()> {
        out.write_all(command.as_ref().as_bytes())
    }
}

#[cfg(not(unix))]
mod platform {
    use super::*;
    pub(crate) use crossterm::cursor::{Hide as HIDE, SetCursorStyle as CursorStyle, Show as SHOW};
    pub(crate) use crossterm::event::{
        DisableBracketedPaste as PASTE_OFF, DisableFocusChange as FOCUS_OFF,
        DisableMouseCapture as MOUSE_OFF, EnableBracketedPaste as PASTE_ON,
        EnableFocusChange as FOCUS_ON, EnableMouseCapture as MOUSE_ON,
        PopKeyboardEnhancementFlags as POP_KEYBOARD,
    };
    use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
    pub(crate) use crossterm::terminal::{
        ClearType, EnterAlternateScreen as ENTER, LeaveAlternateScreen as LEAVE, disable_raw_mode,
        enable_raw_mode, size,
    };

    pub(crate) fn queue(out: &mut impl Write, command: impl crossterm::Command) -> io::Result<()> {
        crossterm::queue!(out, command)
    }

    pub(crate) fn clear(out: &mut impl Write, region: ClearType) -> io::Result<()> {
        queue(out, crossterm::terminal::Clear(region))
    }

    pub(crate) fn move_to(out: &mut impl Write, x: u16, y: u16) -> io::Result<()> {
        queue(out, crossterm::cursor::MoveTo(x, y))
    }

    pub(crate) fn move_to_column(out: &mut impl Write, x: u16) -> io::Result<()> {
        queue(out, crossterm::cursor::MoveToColumn(x))
    }

    pub(crate) fn set_cursor_style(out: &mut impl Write, style: CursorStyle) -> io::Result<()> {
        crossterm::execute!(out, style)
    }

    pub(crate) fn push_keyboard(flags: u8) -> PushKeyboardEnhancementFlags {
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::from_bits_retain(flags))
    }
}
