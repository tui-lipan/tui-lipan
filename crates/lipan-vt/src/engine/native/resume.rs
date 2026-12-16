//! State that a repaint alone cannot reproduce.
use super::*;
use crate::replay::{write_cursor, write_dec_mode, write_grid_repaint};
use std::io::{self, Write};

impl NativeEngine {
    /// Called during the initial 1049 visit, before painting the primary.
    /// A later mode 47 entry can reveal the inactive grid and its key stack.
    pub fn write_retained_alternate(&mut self, writer: &mut impl Write) -> io::Result<()> {
        if self.state.alt() {
            return Ok(());
        }
        self.state.swap();
        let result = self.write_retained_screen(writer);
        self.state.swap();
        result
    }

    fn write_retained_screen(&self, writer: &mut impl Write) -> io::Result<()> {
        let s = &self.state;
        let grid = &s.screen.grid;
        if s.screen.saved.cols != 0
            || (0..grid.rows).any(|y| {
                grid.wrapped(y) || grid.line(y).iter().any(|cell| *cell != Cell::default())
            })
        {
            write_grid_repaint(self, writer, false, |_, _, _| Ok(()))?;
            // Mode 47 copies the primary pen and position on entry. Only the
            // alternate saved cursor survives, not its live position.
            if s.screen.saved.cols != 0 {
                write_cursor(self, writer, grid.rows as u16, grid.cols as u16, false)?;
            }
        }
        self.write_key_stack(writer)
    }

    pub(super) fn write_key_stack(&self, writer: &mut impl Write) -> io::Result<()> {
        let screen = &self.state.screen;
        if let Some((&base, rest)) = screen.keyboard.split_first() {
            if base != 0 {
                write!(writer, "\x1b[={base}u")?;
            }
            for flags in rest.iter().chain([&screen.keys]) {
                write!(writer, "\x1b[>{flags}u")?;
            }
        } else if screen.keys != 0 {
            write!(writer, "\x1b[={}u", screen.keys)?;
        }
        Ok(())
    }

    /// Seed XTSAVE slots while moving the cursor and changing modes is safe.
    pub fn write_saved_modes(&self, writer: &mut impl Write) -> io::Result<()> {
        if let Some(code) = self.state.program.saved_tracking() {
            write!(writer, "\x1b[?{code}h\x1b[?{code}s\x1b[?{code}l")?;
        }
        self.state.saved_modes.write(writer)
    }

    /// Restore the previous graphic for REP, even if it is no longer
    /// on the screen. A private DCS is ignored by other engines. The
    /// origin bit covers DECRC outside the margins, where DECSET 6
    /// would move the live cursor. This must precede any partial CSI.
    pub fn write_continuation(&self, writer: &mut impl Write) -> io::Result<()> {
        let s = &self.state;
        if let Some((r, g, b)) = s.cursor_color {
            write!(writer, "\x1b]12;#{r:02x}{g:02x}{b:02x}\x1b\\")?;
        }
        if !s.alternate_scroll {
            write_dec_mode(writer, 1007, false)?;
        }
        if let Some(blink) = s.blink {
            write_dec_mode(writer, 12, blink)?;
        }
        let last = s.last.map_or(0, u32::from);
        write!(
            writer,
            "\x1bP=1pLIPAN;{last:x};{}\x1b\\",
            u8::from(s.origin)
        )?;
        if let Some(r) = &s.width_recovery {
            let current = s.screen.pen.cursor_pen();
            let original = r.pen.cursor_pen();
            if s.screen.pen != r.pen {
                crate::replay::change_pen(writer, &current, &original)?;
            }
            write!(writer, "{}", r.base)?;
            if s.screen.pen != r.pen {
                crate::replay::change_pen(writer, &original, &current)?;
            }
        }
        Ok(())
    }
}
