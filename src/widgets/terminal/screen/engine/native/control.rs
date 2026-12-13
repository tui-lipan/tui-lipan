//! VT control and semantic dispatch share one incremental parser.
use super::*;
use crate::widgets::terminal::screen::TerminalClipboardTarget;

fn private_flag(code: u16) -> Option<ModeFlags> {
    Some(match code {
        1 => ModeFlags::APP_CURSOR,
        7 => ModeFlags::LINE_WRAP,
        25 => ModeFlags::SHOW_CURSOR,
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
            47 | 1047 | 1049 if on != self.alt() => {
                if on {
                    self.save();
                    self.other = Screen::new(self.config, 0);
                    self.other.grid.x = self.screen.grid.x;
                    self.other.grid.y = self.screen.grid.y;
                    self.other.grid.pending_wrap = self.screen.grid.pending_wrap;
                    self.other.pen = self.screen.pen.clone();
                    self.other.charsets = self.screen.charsets;
                    self.other.charset = self.screen.charset;
                } else {
                    self.step.left_alt_screen = true;
                }
                self.swap();
                self.step.grid_mutated = true;
                self.damage.mark_full();
            }
            1048 => {
                if on {
                    self.save()
                } else {
                    self.restore()
                }
            }
            2026 => self.sync = on,
            2027 => self.grapheme_clustering = on,
            _ => {}
        }
    }

    fn query(&self, code: u16, private: bool) -> Option<bool> {
        if !private {
            return match code {
                4 => Some(self.insert),
                20 => Some(self.newline),
                _ => None,
            };
        }
        match code {
            6 => Some(self.origin),
            12 => Some(
                self.blink
                    .unwrap_or(self.config.default_cursor_style.blinking),
            ),
            47 | 1047 | 1049 => Some(self.alt()),
            2026 => Some(self.sync),
            2027 => Some(self.grapheme_clustering),
            _ => private_flag(code).map(|flag| self.flags.contains(flag)),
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

    fn keyboard(&mut self, prefix: &[u8], bits: u16, operation: u16) {
        let s = &mut self.screen;
        match prefix {
            b">" => {
                if s.keyboard.len() == 16 {
                    s.keyboard.remove(0);
                }
                s.keyboard.push(s.keys);
                s.keys = bits & 31;
            }
            b"<" => {
                let len = s.keyboard.len().saturating_sub(usize::from(bits.max(1)));
                s.keys = s.keyboard.get(len).copied().unwrap_or_default();
                s.keyboard.truncate(len);
            }
            b"=" => match operation {
                0 | 1 => s.keys = bits & 31,
                2 => s.keys |= bits & 31,
                3 => s.keys &= !bits,
                _ => {}
            },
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
            'B' | 'e' => self.relative(n as isize, 0),
            'C' | 'a' => self.relative(0, n as isize),
            'D' => self.relative(0, -(n as isize)),
            'E' => self.relative(n as isize, -(x as isize)),
            'F' => self.relative(-(n as isize), -(x as isize)),
            'G' | '`' => self.relative(0, n as isize - 1 - x as isize),
            'H' | 'f' => self.position(n - 1, m - 1),
            'I' | 'Z' => self.tab(n, action == 'I', false),
            'J' => self.clear(first),
            'K' => match first {
                0 => self.erase(y, x, cols),
                1 => self.erase(y, 0, x + 1),
                2 => self.erase(y, 0, cols),
                _ => {}
            },
            'L' | 'M' if (self.top..self.bottom).contains(&y) => {
                self.scroll(y, self.bottom, n, action == 'M')
            }
            'S' | 'T' => self.scroll(self.top, self.bottom, n, action == 'S'),
            'P' | '@' => self.shift(n, action == '@'),
            'X' => self.erase(y, x, (x + n).min(cols)),
            'b' => {
                if let Some(c) = self.last {
                    for _ in 0..n {
                        self.put(c);
                    }
                }
            }
            'd' => self.position(n - 1, x),
            'g' if first == 0 => self.tabs[x] = false,
            'g' if first == 3 => self.tabs.fill(false),
            'r' => {
                let bottom = if second == 0 { rows } else { m.min(rows) };
                if n <= bottom {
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

impl<O: EngineObserver> Perform for Dispatch<'_, O> {
    #[inline]
    fn print(&mut self, c: char) {
        // Batch printable ASCII only between dispatches. Let vte handle
        // controls, fragmented UTF-8 and strings, even inside long runs.
        if self.len == self.ascii.len() || !c.is_ascii() {
            self.print_pending();
        }
        if c.is_ascii() {
            self.ascii[self.len] = c as u8;
            self.len += 1;
        } else {
            self.state.put(c);
        }
    }
    fn terminated(&self) -> bool {
        self.state.sync
    }

    fn execute(&mut self, byte: u8) {
        self.print_pending();
        let s = &mut *self.state;
        match byte {
            7 => s.bells = s.bells.saturating_add(1),
            8 => s.relative(0, -1),
            9 => s.tab(1, true, true),
            10..=12 => {
                s.index(true);
                if s.newline {
                    s.relative(0, -(s.screen.grid.x as isize));
                }
            }
            13 => s.relative(0, -(s.screen.grid.x as isize)),
            14 => s.screen.charset = 1,
            15 => s.screen.charset = 0,
            _ => {}
        }
    }
    fn esc_dispatch(&mut self, inter: &[u8], ignore: bool, b: u8) {
        self.print_pending();
        if ignore {
            return;
        }
        self.semantic().esc_dispatch(inter, false, b);
        let s = &mut *self.state;
        match (inter, b) {
            (b"", b'7') => s.save(),
            (b"", b'8') => s.restore(),
            (b"", b'=') | (b"", b'>') => s.flags.set(ModeFlags::APP_KEYPAD, b == b'='),
            (b"", b'D') => s.index(true),
            (b"", b'E') => {
                s.index(true);
                s.relative(0, -(s.screen.grid.x as isize));
            }
            (b"", b'M') => s.index(false),
            (b"", b'H') => s.tabs[s.screen.grid.x] = true,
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
                fresh.step.reset = true;
                fresh.step.grid_mutated = true;
                fresh.damage.mark_full();
                *s = fresh;
            }
            (b"#", b'8') => {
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
        if ignore {
            return;
        }
        if !inter.is_empty() {
            self.semantic().csi_dispatch(params, inter, false, action);
            self.anchor();
        }
        let s = &mut *self.state;
        let mut args = params.iter().map(|p| p[0]);
        let a = args.next().unwrap_or(0);
        let b = args.next().unwrap_or(0);
        match (inter, action) {
            (b"", 'm') => s.sgr(params),
            (b"?", 'h' | 'l') => {
                for p in params.iter() {
                    s.private(p[0], action == 'h');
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
            (b" ", 'q') => s.cursor_style(a),
            (b"?", 'u') => self
                .observer
                .respond(format!("\x1b[?{}u", s.screen.keys).into_bytes()),
            (b">" | b"<" | b"=", 'u') => s.keyboard(inter, a, b),
            (b"", 'c') if a == 0 => self.observer.respond(PRIMARY_DEVICE_ATTRIBUTES.to_vec()),
            (b">", 'c') if a == 0 => self.observer.respond(b"\x1b[>0;1;0c".to_vec()),
            (b"", 'n') if a == 5 => self.observer.respond(b"\x1b[0n".to_vec()),
            (b"", 'n') if a == 6 => self.observer.respond(
                format!("\x1b[{};{}R", s.screen.grid.y + 1, s.screen.grid.x + 1).into_bytes(),
            ),
            (b"?$" | b"$", 'p') => {
                let private = inter == b"?$";
                if private && semantic::is_mouse_tracking_mode(a) {
                    return;
                }
                let status = match s.query(a, private) {
                    Some(true) => 1,
                    Some(false) => 2,
                    None => 0,
                };
                let prefix = if private { "?" } else { "" };
                self.observer
                    .respond(format!("\x1b[{prefix}{a};{status}$y").into_bytes());
            }
            (b"", 't') => {
                let (rows, cols, cell) = s.geometry;
                match a {
                    14 => self.observer.respond(
                        format!(
                            "\x1b[4;{};{}t",
                            u32::from(rows) * u32::from(cell.height),
                            u32::from(cols) * u32::from(cell.width)
                        )
                        .into_bytes(),
                    ),
                    18 => self
                        .observer
                        .respond(format!("\x1b[8;{rows};{cols}t").into_bytes()),
                    22 => {
                        if s.titles.len() == 64 {
                            s.titles.remove(0);
                        }
                        s.titles.push(s.title.clone());
                    }
                    23 => {
                        if let Some(title) = s.titles.pop() {
                            s.title = title;
                        }
                    }
                    _ => {}
                }
            }
            (b"", _) => s.edit(action, a, b),
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        self.print_pending();
        self.semantic().osc_dispatch(params, bell);
        self.anchor();
        let s = &mut *self.state;
        let Some((&cmd, rest)) = params.split_first() else {
            return;
        };
        let term = if bell { "\x07" } else { "\x1b\\" };
        match (cmd, rest) {
            (b"0" | b"2", _) => {
                let value = rest.join(&b';');
                s.title = Some(String::from_utf8_lossy(&value).trim().to_owned());
            }
            (b"8", [_, uri @ ..]) => s.link(&String::from_utf8_lossy(&uri.join(&b';'))),
            (b"52", [target, text, ..]) => {
                use base64::Engine as _;
                let target = match target.first() {
                    Some(b'p' | b's') => TerminalClipboardTarget::Selection,
                    Some(b'c') | None => TerminalClipboardTarget::Clipboard,
                    _ => return,
                };
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(text)
                    && let Ok(text) = String::from_utf8(bytes)
                {
                    s.clipboard.push(TerminalClipboardEvent { target, text });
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
                        reply_color(
                            self.observer,
                            ["10", "11", "12"][slot],
                            query_color(&s.palette, 256 + slot),
                            term,
                        );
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
