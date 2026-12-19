//! VT control and semantic dispatch share one incremental parser.
use super::*;
use crate::TerminalClipboardTarget;

const MAX_TITLE_LEN: usize = 1024;
const MAX_CLIPBOARD_EVENTS: usize = 1024;
const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum ModeStatus {
    NotRecognized = 0,
    Set = 1,
    Reset = 2,
    PermanentlySet = 3,
    PermanentlyReset = 4,
}

impl ModeStatus {
    fn from_bool(enabled: bool) -> Self {
        if enabled { Self::Set } else { Self::Reset }
    }
}

/// Fixed-size saved DEC private modes for `XTSAVE` (`CSI ? Pm s`) and `XTRESTORE` (`CSI ? Pm r`).
#[derive(Clone, Copy)]
pub(super) struct SavedModes {
    flags: ModeFlags,
    origin: bool,
    alternate_scroll: bool,
    blink: Option<bool>,
}

impl Default for SavedModes {
    fn default() -> Self {
        let mut flags = ModeFlags::LINE_WRAP;
        flags.set(ModeFlags::SHOW_CURSOR, true);
        Self {
            flags,
            origin: false,
            alternate_scroll: true,
            blink: None,
        }
    }
}

impl SavedModes {
    pub(super) fn write(&self, writer: &mut impl std::io::Write) -> std::io::Result<()> {
        let defaults = Self::default();
        let mut save = |code, enabled| {
            crate::replay::write_dec_mode(writer, code, enabled)?;
            write!(writer, "\x1b[?{code}s")?;
            crate::replay::write_dec_mode(writer, code, !enabled)
        };
        for code in [1, 7, 25, 66, 1004, 1005, 1006, 1015, 1016, 2004] {
            let Some(flag) = private_flag(code) else {
                continue;
            };
            if self.flags.contains(flag) != defaults.flags.contains(flag) {
                save(code, self.flags.contains(flag))?;
            }
        }
        if self.origin {
            save(6, true)?;
        }
        if !self.alternate_scroll {
            save(1007, false)?;
        }
        if let Some(blink) = self.blink {
            save(12, blink)?;
            writer.write_all(b"\x1b[0 q")?;
        }
        Ok(())
    }
}

pub(super) fn no_params(params: &Params) -> bool {
    let mut iter = params.iter();
    match iter.next() {
        None => true,
        Some(&[0]) => iter.next().is_none(),
        Some(_) => false,
    }
}

fn single_param(params: &Params) -> Option<u16> {
    let mut iter = params.iter();
    let &[value] = iter.next()? else {
        return None;
    };
    iter.next().is_none().then_some(value)
}

fn one_or_two_params(params: &Params) -> Option<(u16, Option<u16>)> {
    let mut iter = params.iter();
    let &[first] = iter.next()? else {
        return None;
    };
    let second = match iter.next() {
        None => None,
        Some(&[value]) => Some(value),
        Some(_) => return None,
    };
    iter.next().is_none().then_some((first, second))
}

fn private_flag(code: u16) -> Option<ModeFlags> {
    Some(match code {
        1 => ModeFlags::APP_CURSOR,
        7 => ModeFlags::LINE_WRAP,
        25 => ModeFlags::SHOW_CURSOR,
        66 => ModeFlags::APP_KEYPAD,
        1004 => ModeFlags::FOCUS_IN_OUT,
        1005 => ModeFlags::UTF8_MOUSE,
        1006 => ModeFlags::SGR_MOUSE,
        1015 => ModeFlags::URXVT_MOUSE,
        1016 => ModeFlags::SGR_PIXELS_MOUSE,
        2004 => ModeFlags::BRACKETED_PASTE,
        _ => return None,
    })
}

impl State {
    fn private(&mut self, code: u16, on: bool) {
        if let Some(flag) = private_flag(code) {
            if on && matches!(code, 1005 | 1006) {
                self.flags.set(ModeFlags::UTF8_MOUSE, false);
                self.flags.set(ModeFlags::SGR_MOUSE, false);
            }
            self.flags.set(flag, on);
            return;
        }
        match code {
            6 => {
                self.origin = on;
                self.position(0, 0);
            }
            12 => self.blink = Some(on),
            1007 => self.alternate_scroll = on,
            47 | 1047 | 1049 => self.switch_alt_screen(code, on),
            1048 => {
                self.save_cursor_mode = on;
                if on { self.save() } else { self.restore() }
            }
            2026 => self.sync = on,
            2027 => self.grapheme_clustering = on,
            _ => {}
        }
    }

    fn switch_alt_screen(&mut self, code: u16, on: bool) {
        let alt = self.alt();
        if code == 1049 && on {
            // Mode 1049 always saves the active cursor and clears the alternate screen,
            // even when already on it (e.g. `CSI ? 47 h ... CSI ? 1049 h` or repeated `1049h`).
            self.save();
            if !alt {
                // Both grids resize together. Reuse the alternate grid (no
                // history), resetting its saved cursor and keyboard stack.
                self.other.saved = SavedCursor::default();
                self.other.keyboard.clear();
                self.other.keys = 0;
                self.copy_cursor_to_other();
                self.swap();
                self.alt_saved_primary = true;
            }
            self.clear(2);
            // First entry transfers the primary cursor, including any
            // deferred advance. Clearing an already active alternate
            // screen cancels its pending wrap just like ED 2.
            if alt {
                self.screen.grid.pending_wrap = false;
            }
            self.step.grid_mutated = true;
            self.damage.mark_full();
            return;
        }
        if on == alt {
            return;
        }
        if on {
            // Modes 47 and 1047 enter the alternate screen without clearing it or clobbering
            // the primary screen's DECSC saved cursor.
            self.copy_cursor_to_other();
            self.alt_saved_primary = false;
        } else {
            if code == 1047 {
                // Mode 1047 clears the alternate screen on exit.
                self.clear(2);
            }
            if code != 1049 {
                self.copy_cursor_to_other();
            }
            self.step.left_alt_screen = true;
        }
        self.swap();
        if !on {
            // When entered via 1049h, primary's grid cursor already tracks any resize/reflow
            // that occurred while hidden; only restore from DECSC when another mode entered alt.
            if code == 1049 && !self.alt_saved_primary {
                self.restore();
            }
            self.alt_saved_primary = false;
        }
        self.step.grid_mutated = true;
        self.damage.mark_full();
    }

    fn copy_cursor_to_other(&mut self) {
        self.other.grid.x = self.screen.grid.x.min(self.other.grid.cols - 1);
        self.other.grid.y = self.screen.grid.y.min(self.other.grid.rows - 1);
        self.other.grid.pending_wrap = self.screen.grid.pending_wrap
            && (self.screen.grid.cols == self.other.grid.cols
                || self.other.grid.x + 1 == self.other.grid.cols);
        self.other.pen = self.screen.pen.clone();
        self.other.charsets = self.screen.charsets;
        self.other.charset = self.screen.charset;
    }

    fn save_private_mode(&mut self, code: u16) {
        if let Some(flag) = private_flag(code) {
            self.saved_modes.flags.set(flag, self.flags.contains(flag));
            return;
        }
        match code {
            6 => self.saved_modes.origin = self.origin,
            12 => self.saved_modes.blink = self.blink,
            1007 => self.saved_modes.alternate_scroll = self.alternate_scroll,
            _ => {}
        }
    }

    fn restore_private_mode(&mut self, code: u16) {
        if let Some(flag) = private_flag(code) {
            let on = self.saved_modes.flags.contains(flag);
            self.private(code, on);
            return;
        }
        match code {
            6 => self.private(6, self.saved_modes.origin),
            12 => self.blink = self.saved_modes.blink,
            1007 => self.alternate_scroll = self.saved_modes.alternate_scroll,
            _ => {}
        }
    }

    fn query(&self, code: u16, private: bool) -> ModeStatus {
        if !private {
            return match code {
                // Standard unimplemented ECMA-48 modes are permanently reset (matching xterm/Ghostty).
                1 | 5 | 7 | 10 | 11 | 13..=19 => ModeStatus::PermanentlyReset,
                4 => ModeStatus::from_bool(self.insert),
                // SRM (Send/Receive Mode): local echo is unsupported, so SRM is permanently set.
                12 => ModeStatus::PermanentlySet,
                20 => ModeStatus::from_bool(self.newline),
                _ => ModeStatus::NotRecognized,
            };
        }
        match code {
            6 => ModeStatus::from_bool(self.origin),
            12 => ModeStatus::from_bool(
                self.blink
                    .unwrap_or(self.config.default_cursor_style.blinking),
            ),
            47 | 1047 | 1049 => ModeStatus::from_bool(self.alt()),
            // DECECM: erasing always fills with the active background color (permanently reset).
            117 => ModeStatus::PermanentlyReset,
            1007 => ModeStatus::from_bool(self.alternate_scroll),
            1048 => ModeStatus::from_bool(self.save_cursor_mode),
            2026 => ModeStatus::from_bool(self.sync),
            2027 => ModeStatus::from_bool(self.grapheme_clustering),
            _ => private_flag(code).map_or(ModeStatus::NotRecognized, |flag| {
                ModeStatus::from_bool(self.flags.contains(flag))
            }),
        }
    }

    fn soft_reset(&mut self) {
        self.flags.set(ModeFlags::SHOW_CURSOR, true);
        self.flags.set(ModeFlags::LINE_WRAP, true);
        self.flags.set(ModeFlags::APP_CURSOR, false);
        self.flags.set(ModeFlags::APP_KEYPAD, false);
        self.insert = false;
        self.origin = false;
        self.top = 0;
        self.bottom = self.screen.grid.rows;
        self.screen.pen = Cell::default();
        self.screen.saved = SavedCursor::default();
        self.screen.charsets = [false; 4];
        self.screen.charset = 0;
        self.shape = None;
        self.blink = None;
        self.last = None;
    }

    fn cursor_report_pos(&self) -> (usize, usize) {
        let g = &self.screen.grid;
        let row = if self.origin {
            g.y.saturating_sub(self.top) + 1
        } else {
            g.y + 1
        };
        (row, g.x + 1)
    }

    fn erase_line(&mut self, mode: u16) {
        let g = &self.screen.grid;
        let (x, y, cols) = (g.x, g.y, g.cols);
        match mode {
            0 => self.erase(y, x, cols),
            1 => self.erase(y, 0, x + 1),
            2 => self.erase(y, 0, cols),
            _ => {}
        }
    }

    fn reset_tabs(&mut self) {
        for (i, stop) in self.tabs.iter_mut().enumerate() {
            *stop = i % 8 == 0;
        }
    }

    fn cursor_style(&mut self, n: u16) {
        if n > 6 {
            return;
        }
        self.blink = (n != 0).then_some(n % 2 == 1);
        self.shape = match n {
            1 | 2 => Some(EngineCursorShape::Block),
            3 | 4 => Some(EngineCursorShape::Underline),
            5 | 6 => Some(EngineCursorShape::Beam),
            _ => None,
        };
    }

    fn keyboard_push(&mut self, bits: u16) {
        let s = &mut self.screen;
        if s.keyboard.len() == 16 {
            s.keyboard.remove(0);
        }
        s.keyboard.push(s.keys);
        s.keys = bits & 31;
    }

    fn keyboard_pop(&mut self, count: u16) {
        let s = &mut self.screen;
        let len = s.keyboard.len().saturating_sub(usize::from(count.max(1)));
        s.keys = s.keyboard.get(len).copied().unwrap_or_default();
        s.keyboard.truncate(len);
    }

    fn keyboard_set(&mut self, bits: u16, operation: u16) {
        let s = &mut self.screen;
        match operation {
            1 => s.keys = bits & 31,
            2 => s.keys |= bits & 31,
            3 => s.keys &= !bits,
            _ => {}
        }
    }

    fn edit(&mut self, action: char, first: u16, second: u16) {
        let n = usize::from(first.max(1));
        let m = usize::from(second.max(1));
        let grid = &self.screen.grid;
        let (x, y, cols, rows) = (grid.x, grid.y, grid.cols, grid.rows);
        match action {
            'A' => self.relative(-(n as isize), 0),
            // VPR addresses a row relative to the cursor. Only origin
            // mode constrains that address to the scrolling region.
            'e' if !self.origin => self.position(y + n, x),
            'B' | 'e' => self.relative(n as isize, 0),
            'C' | 'a' => self.relative(0, n as isize),
            'D' => self.relative(0, -(n as isize)),
            'E' => self.relative(n as isize, -(x as isize)),
            'F' => self.relative(-(n as isize), -(x as isize)),
            'G' | '`' => self.relative(0, n as isize - 1 - x as isize),
            'H' | 'f' => self.position(n - 1, m - 1),
            'I' | 'Z' => self.tab(n, action == 'I', false),
            // Like xterm, erasing and shifting cells in place cancels a
            // pending wrap, so the next print lands at the right margin.
            'J' if first <= 2 => {
                self.clear(first);
                self.screen.grid.pending_wrap = false;
            }
            'J' => self.clear(first),
            'K' if first <= 2 => {
                self.erase_line(first);
                self.screen.grid.pending_wrap = false;
            }
            'L' | 'M' if (self.top..self.bottom).contains(&y) => {
                self.scroll(y, self.bottom, n, action == 'M');
                self.relative(0, -(x as isize));
            }
            'S' | 'T' => self.scroll(self.top, self.bottom, n, action == 'S'),
            'P' | '@' => {
                self.shift(n, action == '@');
                self.screen.grid.pending_wrap = false;
            }
            'X' => {
                self.erase(y, x, (x + n).min(cols));
                self.screen.grid.pending_wrap = false;
            }
            'b' => {
                if let Some(c) = self.last {
                    // REP is commonly used to fill a row. A printable ASCII
                    // run can use the same style, wrap and damage handling as
                    // literal text, without allocating for the repeat count.
                    if n >= 8 && matches!(c, ' '..='~') {
                        let block = [c as u8; 256];
                        let mut remaining = n;
                        while remaining > 0 {
                            let len = remaining.min(block.len());
                            self.print_ascii(&block[..len]);
                            remaining -= len;
                        }
                    } else {
                        for _ in 0..n {
                            self.put(c);
                        }
                    }
                }
            }
            'd' => self.position(n - 1, x),
            'g' if first == 0 => self.tabs[x] = false,
            'g' if first == 3 => self.tabs.fill(false),
            'r' => {
                let bottom = if second == 0 { rows } else { m.min(rows) };
                if n < bottom {
                    self.top = n - 1;
                    self.bottom = bottom;
                    self.position(0, 0);
                }
            }
            's' => self.save(),
            'u' => self.restore(),
            _ => {}
        }
    }
}

impl<O: EngineObserver> Dispatch<'_, O> {
    /// Handle common cursor, margin and erase commands between printable runs.
    /// Leave all other private modes, intermediates, subparameters and
    /// extra arguments to the decoder without changing state.
    pub(super) fn edit_csi(&mut self, sequence: &[u8]) -> bool {
        let [0x1b, b'[', params @ .., action] = sequence else {
            return false;
        };
        if params == b"?25" && matches!(action, b'h' | b'l') {
            self.print_pending();
            self.state.dcs.cancel_pending();
            // Cursor visibility alone has no program-mode or pointer
            // side effects. Preserve private CSI anchor ordering.
            self.anchor();
            self.state.width_recovery = None;
            self.state.private(25, *action == b'h');
            return true;
        }
        if !matches!(
            action,
            b'@'..=b'M' | b'P' | b'S' | b'T' | b'X' | b'b' | b'f' | b'r'
        ) {
            return false;
        }
        // Match the decoder's zero defaults and saturating numeric parameters.
        let mut first = None;
        let mut value = 0u16;
        for &byte in params {
            match byte {
                b'0'..=b'9' => {
                    value = value
                        .saturating_mul(10)
                        .saturating_add(u16::from(byte - b'0'));
                }
                b';' if first.is_none() => {
                    first = Some(value);
                    value = 0;
                }
                _ => return false,
            }
        }
        let (a, b) = match first {
            Some(a) => (a, value),
            None => (value, 0),
        };
        self.print_pending();
        self.state.dcs.cancel_pending();
        self.state.width_recovery = None;
        self.state.edit(char::from(*action), a, b);
        true
    }
}

impl<O: EngineObserver> Perform for Dispatch<'_, O> {
    #[inline]
    fn print(&mut self, c: char) {
        if self.state.dcs.has_pending() {
            self.state.dcs.cancel_pending();
        }
        // Batch printable ASCII only between dispatches. Let the decoder handle
        // controls, fragmented UTF-8 and strings, even inside long runs.
        if self.len == self.ascii.len() || !c.is_ascii() {
            self.print_pending();
        }
        if c.is_ascii() {
            self.ascii[self.len] = c as u8;
            self.len += 1;
        } else {
            // Keep the live row cache when the decoder completes a split letter.
            if c.len_utf8() != 2 || !self.state.append_letters(c.encode_utf8(&mut [0; 4])) {
                self.state.put(c);
            }
        }
    }
    fn cancel_dcs(&mut self) {
        self.state.dcs.cancel_pending();
    }

    fn cancel_osc(&mut self, params: &[&[u8]]) {
        // A cancelled prompt closes the shared lifecycle tap. Never
        // publish other partial payloads, especially clipboard writes.
        self.print_pending();
        if matches!(params, [b"133", ..]) {
            self.observer.osc(params);
        }
        self.anchor();
    }

    fn hook(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.print_pending();
        self.state.width_recovery = None;
        self.state.dcs.hook(params, inter, ignore, action);
    }

    fn put(&mut self, byte: u8) {
        self.state.dcs.put(byte);
    }

    fn unhook(&mut self) {
        self.state.dcs.unhook();
    }

    fn execute(&mut self, byte: u8) {
        self.print_pending();
        self.state.dcs.cancel_pending();
        let s = &mut *self.state;
        // The image scanner can inject CAN after a held OSC terminator.
        // Cancelling that escape does not move or commit the last glyph.
        if byte != 0x18 {
            s.width_recovery = None;
        }
        match byte {
            7 => s.bells = s.bells.saturating_add(1),
            8 => s.relative(0, -1),
            9 => s.tab(1, true, true),
            10..=12 => s.line_feed(),
            13 => s.carriage_return(),
            14 => s.screen.charset = 1,
            15 => s.screen.charset = 0,
            _ => {}
        }
    }
    fn esc_dispatch(&mut self, inter: &[u8], ignore: bool, b: u8) {
        self.print_pending();
        if !ignore && inter.is_empty() && b == b'\\' {
            self.state.dispatch_dcs_st(self.observer);
            return;
        }
        self.state.dcs.cancel_pending();
        if ignore {
            return;
        }
        self.semantic().esc_dispatch(inter, false, b);
        let s = &mut *self.state;
        s.width_recovery = None;
        match (inter, b) {
            (b"", b'7') => s.save(),
            (b"", b'8') => s.restore(),
            (b"", b'=') | (b"", b'>') => s.flags.set(ModeFlags::APP_KEYPAD, b == b'='),
            (b"", b'D') => s.index(true),
            (b"", b'E') => {
                s.index(true);
                s.carriage_return();
            }
            (b"", b'M') => s.index(false),
            (b"", b'H') => s.tabs[s.screen.grid.x] = true,
            (b"", b'Z') => self.observer.respond(PRIMARY_DEVICE_ATTRIBUTES.to_vec()),
            (b"", b'n') => s.screen.charset = 2,
            (b"", b'o') => s.screen.charset = 3,
            (b"", b'c') => {
                self.flush();
                let s = &mut *self.state;
                let mut fresh = State::new(s.config, s.default_grapheme_clustering);
                fresh.geometry = s.geometry;
                fresh.palette = s.palette;
                // The outer screen retains the last reported title on RIS.
                fresh.title = s.title.take();
                fresh.bells = s.bells;
                fresh.clipboard = std::mem::take(&mut s.clipboard);
                fresh.history_clear_epoch = s.history_clear_epoch.wrapping_add(1);
                fresh.step.reset = true;
                fresh.step.grid_mutated = true;
                fresh.damage.mark_full();
                *s = fresh;
            }
            (b"#", b'8') => {
                s.top = 0;
                s.bottom = s.screen.grid.rows;
                s.origin = false;
                s.position(0, 0);
                let g = &mut s.screen.grid;
                for y in 0..g.rows {
                    g.line_mut(y).fill(Cell {
                        c: 'E',
                        ..Cell::default()
                    });
                    g.set_wrapped(y, false);
                }
                s.step.grid_mutated = true;
                s.damage.mark_full();
            }
            ([slot @ b'('..=b'+'], b'0' | b'B') => {
                s.screen.charsets[(slot - b'(') as usize] = b == b'0'
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.print_pending();
        self.state.dcs.cancel_pending();
        if ignore {
            return;
        }
        if !inter.is_empty() {
            self.semantic().csi_dispatch(params, inter, false, action);
            self.anchor();
        }
        let s = &mut *self.state;
        if action != 'm' {
            s.width_recovery = None;
        }
        let mut args = params.iter().map(|p| p[0]);
        let a = args.next().unwrap_or(0);
        let b = args.next().unwrap_or(0);
        match (inter, action) {
            (b"", 'm') => s.sgr(params),
            (b"?", 'm') if single_param(params) == Some(4) => {
                let level = match s.program.modify_other_keys() {
                    ModifyOtherKeys::Off => 0,
                    ModifyOtherKeys::Level1 => 1,
                    ModifyOtherKeys::Level2 => 2,
                };
                self.observer
                    .respond(format!("\x1b[>4;{level}m").into_bytes());
            }
            (b"?", 'h' | 'l') => {
                for p in params.iter() {
                    s.private(p[0], action == 'h');
                }
            }
            (b"?", 's') => {
                for p in params.iter() {
                    s.save_private_mode(p[0]);
                }
            }
            (b"?", 'r') => {
                for p in params.iter() {
                    s.restore_private_mode(p[0]);
                }
            }
            (b"", 'h' | 'l') => {
                for p in params.iter() {
                    match p[0] {
                        4 => s.insert = action == 'h',
                        20 => s.newline = action == 'h',
                        _ => {}
                    }
                }
            }
            (b"!", 'p') if no_params(params) => {
                s.soft_reset();
                // DECSTR resets modifyOtherKeys in xterm and Ghostty; reset ProgramModes too.
                self.semantic()
                    .csi_dispatch(&Params::default(), b">", false, 'm');
            }
            (b">", 'n') if no_params(params) => {
                // `CSI > n` disables all xterm key-modifier options, including modifyOtherKeys.
                self.semantic()
                    .csi_dispatch(&Params::default(), b">", false, 'm');
            }
            (b" ", 'q') => {
                if let Some(style) = single_param(params) {
                    s.cursor_style(style);
                }
            }
            (b"?", 'u') if no_params(params) => self
                .observer
                .respond(format!("\x1b[?{}u", s.screen.keys).into_bytes()),
            (b">", 'u') => {
                if let Some(bits) = single_param(params) {
                    s.keyboard_push(bits);
                }
            }
            (b"<", 'u') => {
                if let Some(count) = single_param(params) {
                    s.keyboard_pop(count);
                }
            }
            (b"=", 'u') => {
                if let Some((bits, mode)) = one_or_two_params(params) {
                    s.keyboard_set(bits, mode.unwrap_or(1));
                }
            }
            (b"", 'c') if single_param(params) == Some(0) => {
                self.observer.respond(PRIMARY_DEVICE_ATTRIBUTES.to_vec())
            }
            (b">", 'c') if single_param(params) == Some(0) => {
                self.observer.respond(b"\x1b[>0;1;0c".to_vec())
            }
            (b"=", 'c') if single_param(params) == Some(0) => {
                self.observer.respond(b"\x1bP!|00000000\x1b\\".to_vec())
            }
            (b"", 'n') => match single_param(params) {
                Some(5) => self.observer.respond(b"\x1b[0n".to_vec()),
                Some(6) => {
                    let (row, col) = s.cursor_report_pos();
                    self.observer
                        .respond(format!("\x1b[{row};{col}R").into_bytes());
                }
                _ => {}
            },
            (b"?", 'n') if single_param(params) == Some(6) => {
                let (row, col) = s.cursor_report_pos();
                self.observer
                    .respond(format!("\x1b[?{row};{col};1R").into_bytes());
            }
            (b"?$" | b"$", 'p') => {
                let Some(mode) = single_param(params) else {
                    return;
                };
                let private = inter == b"?$";
                if private && semantic::is_mouse_tracking_mode(mode) {
                    return;
                }
                let status = s.query(mode, private) as u8;
                let prefix = if private { "?" } else { "" };
                self.observer
                    .respond(format!("\x1b[{prefix}{mode};{status}$y").into_bytes());
            }
            (b"", 'W') => match single_param(params) {
                Some(0) => s.tabs[s.screen.grid.x] = true,
                Some(2) => s.tabs[s.screen.grid.x] = false,
                Some(5) => s.tabs.fill(false),
                _ => {}
            },
            (b"?", 'W') if single_param(params) == Some(5) => s.reset_tabs(),
            (b"\"", 'q') => match single_param(params) {
                Some(1) => s.screen.pen.flags |= CellAttrs::PROTECTED.bits(),
                Some(0 | 2) => s.screen.pen.flags &= !CellAttrs::PROTECTED.bits(),
                _ => {}
            },
            (b"?", 'J' | 'K') if single_param(params).is_some_and(|m| m <= 2) => {
                s.selective_erase(a, action == 'J');
            }
            (b"", 't') => {
                let (rows, cols, cell) = s.geometry;
                match single_param(params) {
                    Some(14) => self.observer.respond(
                        format!(
                            "\x1b[4;{};{}t",
                            u32::from(rows) * u32::from(cell.height),
                            u32::from(cols) * u32::from(cell.width)
                        )
                        .into_bytes(),
                    ),
                    Some(16) => self
                        .observer
                        .respond(format!("\x1b[6;{};{}t", cell.height, cell.width).into_bytes()),
                    Some(18) => self
                        .observer
                        .respond(format!("\x1b[8;{rows};{cols}t").into_bytes()),
                    Some(19) => self
                        .observer
                        .respond(format!("\x1b[9;{rows};{cols}t").into_bytes()),
                    _ if params.len() <= 3 && params.iter().all(|p| p.len() == 1) => match a {
                        22 if matches!(b, 0 | 2) => {
                            if s.titles.len() == 64 {
                                s.titles.remove(0);
                            }
                            s.titles.push(s.title.clone());
                        }
                        23 if matches!(b, 0 | 2) => {
                            if let Some(title) = s.titles.pop() {
                                s.title = title;
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            (b"", 'r') if params.len() > 2 => {}
            (b"", _) => s.edit(action, a, b),
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        self.print_pending();
        self.state.dcs.cancel_pending();
        self.semantic().osc_dispatch(params, bell);
        self.anchor();
        let s = &mut *self.state;
        let Some((&cmd, rest)) = params.split_first() else {
            return;
        };
        let term = if bell { "\x07" } else { "\x1b\\" };
        match (cmd, rest) {
            (b"0" | b"2", [_, ..]) => {
                s.title = Some(bounded_title(rest));
            }
            (b"8", [_, uri]) => s.link(&String::from_utf8_lossy(uri)),
            (b"8", [_, uri @ ..]) => s.link(&String::from_utf8_lossy(&uri.join(&b';'))),
            (b"52", [target, text, ..]) => {
                use base64::Engine as _;
                let queue = &mut s.clipboard;
                if queue.events.len() >= MAX_CLIPBOARD_EVENTS || queue.used >= MAX_CLIPBOARD_BYTES {
                    return;
                }
                let target = match target.first() {
                    Some(b'p' | b's') => TerminalClipboardTarget::Selection,
                    Some(b'c') | None => TerminalClipboardTarget::Clipboard,
                    _ => return,
                };
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(text)
                    && let Ok(text) = String::from_utf8(bytes)
                {
                    // Keep the first requests in order. A write that exceeds
                    // the budget also blocks smaller writes until the next drain.
                    queue.used += text.len();
                    if queue.used <= MAX_CLIPBOARD_BYTES {
                        queue.events.push(TerminalClipboardEvent { target, text });
                    }
                }
            }
            (b"4", _) => {
                for &[index, value] in rest.as_chunks::<2>().0 {
                    if value == b"?"
                        && let Some(i) = number(index)
                    {
                        reply_color(
                            self.observer,
                            &format!("4;{i}"),
                            query_color(&s.palette, i.into()),
                            term,
                        );
                    }
                }
            }
            (b"10" | b"11" | b"12", _) => {
                for (i, value) in rest.iter().enumerate() {
                    let slot = usize::from(cmd[1] - b'0') + i;
                    if slot > 2 {
                        break;
                    }
                    if *value == b"?" {
                        let rgb = if slot == 2 {
                            s.cursor_color
                                .unwrap_or_else(|| query_color(&s.palette, 256 + slot))
                        } else {
                            query_color(&s.palette, 256 + slot)
                        };
                        reply_color(self.observer, ["10", "11", "12"][slot], rgb, term);
                    } else if slot == 2
                        && let Some(rgb) = color(value)
                    {
                        s.cursor_color = Some(rgb);
                    }
                }
            }
            (b"112", _) => s.cursor_color = None,
            (b"50", [p, ..]) => {
                if let Some(code) = p.strip_prefix(b"CursorShape=") {
                    s.shape = match code {
                        b"0" => Some(EngineCursorShape::Block),
                        b"1" => Some(EngineCursorShape::Beam),
                        b"2" => Some(EngineCursorShape::Underline),
                        _ => s.shape,
                    };
                }
            }
            _ => {}
        }
    }
}

fn bounded_title(parts: &[&[u8]]) -> String {
    let mut raw = Vec::with_capacity(
        parts
            .iter()
            .map(|p| p.len())
            .sum::<usize>()
            .saturating_add(parts.len().saturating_sub(1))
            .min(MAX_TITLE_LEN),
    );
    for (i, part) in parts.iter().enumerate() {
        if i != 0 {
            if raw.len() == MAX_TITLE_LEN {
                break;
            }
            raw.push(b';');
        }
        let take = (MAX_TITLE_LEN - raw.len()).min(part.len());
        raw.extend_from_slice(&part[..take]);
        if raw.len() == MAX_TITLE_LEN {
            break;
        }
    }
    let mut title = String::from_utf8_lossy(&raw).trim().to_owned();
    if title.len() > MAX_TITLE_LEN {
        title.truncate(title.floor_char_boundary(MAX_TITLE_LEN));
    }
    title
}

fn number(bytes: &[u8]) -> Option<u8> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
fn reply_color(
    observer: &mut impl EngineObserver,
    prefix: &str,
    (r, g, b): (u8, u8, u8),
    term: &str,
) {
    observer.respond(
        format!("\x1b]{prefix};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}{term}")
            .into_bytes(),
    );
}

fn color(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    fn channel(bytes: &[u8]) -> Option<u8> {
        if !(1..=4).contains(&bytes.len()) {
            return None;
        }
        let value = u32::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()?;
        Some((value * 255 / ((1u32 << (4 * bytes.len())) - 1)) as u8)
    }
    let parts = if let Some(hex) = bytes.strip_prefix(b"#") {
        if hex.is_empty() || !hex.len().is_multiple_of(3) {
            return None;
        }
        let n = hex.len() / 3;
        [&hex[..n], &hex[n..2 * n], &hex[2 * n..]]
    } else {
        let mut parts = bytes.strip_prefix(b"rgb:")?.split(|&x| x == b'/');
        let triple = [parts.next()?, parts.next()?, parts.next()?];
        if parts.next().is_some() {
            return None;
        }
        triple
    };
    Some((channel(parts[0])?, channel(parts[1])?, channel(parts[2])?))
}
