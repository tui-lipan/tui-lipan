//! Streaming boundaries shared by startup probes and the live decoder. A byte belongs to
//! exactly one frame. In particular pasted text never answers a query or changes input modes.

const PASTE_END: &[u8] = b"\x1b[201~";
const MAX_CONTROL: usize = 16 * 1024;

#[derive(Default)]
pub(crate) struct Framer {
    state: State,
    bytes: Vec<u8>,
    /// Startup probe reads expect Kitty graphics APC replies (`ESC _ ... ST`).
    /// Live input does not solicit APC, and legacy terminals encode `Alt+_` as `ESC _`.
    accept_apc: bool,
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Ground,
    Escape,
    Utf8(u8),
    Fixed(u8),
    Csi,
    String {
        osc: bool,
        escape: bool,
    },
    Paste,
}

pub(crate) enum Frame<'a> {
    Input(&'a [u8]),
    Osc(&'a [u8]),
    Paste(Vec<u8>),
}

impl Framer {
    /// Framing for startup probe reads, where Kitty graphics APC replies (`ESC _ ... ST`) must
    /// be separated from concurrent user input.
    pub(crate) fn for_startup() -> Self {
        Self {
            accept_apc: true,
            ..Self::default()
        }
    }

    pub(crate) fn at_input_boundary(&self) -> bool {
        self.state == State::Ground
    }

    /// Only a lone Escape is ambiguous. A slow read must never truncate another frame.
    pub(crate) fn settle(&mut self) -> bool {
        if self.state != State::Escape {
            return false;
        }
        self.state = State::Ground;
        true
    }

    pub(crate) fn restarts(&self, byte: u8) -> bool {
        (matches!(self.state, State::Utf8(_)) && byte & 0xc0 != 0x80)
            || (self.state == State::Csi && byte == 27)
    }

    pub(crate) fn advance(&mut self, byte: u8) -> Option<Frame<'_>> {
        use State::*;
        if self.restarts(byte) {
            self.state = Ground;
        }
        if self.state == Ground {
            self.bytes.clear();
        }
        // Keep one byte past the limit as an overflow flag. Even discarded control
        // strings consume through their terminator so their tail cannot inject input.
        if self.bytes.len() <= MAX_CONTROL || self.state == Paste {
            self.bytes.push(byte);
        }
        self.state = match self.state {
            Ground if byte == 27 => Escape,
            Escape if byte == b'[' => Csi,
            Escape if byte == b'O' => Fixed(1),
            // Live input only frames OSC and DCS as control strings; APC (`ESC _`), PM (`ESC ^`)
            // and SOS (`ESC X`) collide with legacy Alt shortcuts (`Alt+_`, `Alt+^`,
            // `Alt+Shift+X`). Startup probes opt into APC for Kitty graphics replies.
            Escape if matches!(byte, b']' | b'P') || (self.accept_apc && byte == b'_') => String {
                osc: byte == b']',
                escape: false,
            },
            Ground | Escape => match byte {
                0xc2..=0xdf => Utf8(1),
                0xe0..=0xef => Utf8(2),
                0xf0..=0xf4 => Utf8(3),
                _ => Ground,
            },
            Utf8(1) | Fixed(1) => Ground,
            Utf8(n) => Utf8(n - 1),
            Fixed(n) => Fixed(n - 1),
            Csi if self.bytes == b"\x1b[M" => Fixed(3),
            Csi if self.bytes == b"\x1b[[" => Fixed(1),
            Csi if self.bytes == b"\x1b[200~" => {
                self.bytes.clear();
                Paste
            }
            Csi if (0x40..=0x7e).contains(&byte) => Ground,
            Csi => Csi,
            Paste if self.bytes.ends_with(PASTE_END) => {
                self.state = Ground;
                self.bytes.truncate(self.bytes.len() - PASTE_END.len());
                return Some(Frame::Paste(std::mem::take(&mut self.bytes)));
            }
            Paste => Paste,
            String { osc, escape } if (escape && byte == b'\\') || (osc && byte == 7) => {
                self.state = Ground;
                if !osc || self.bytes.len() > MAX_CONTROL {
                    return None;
                }
                let end = self.bytes.len() - if byte == 7 { 1 } else { 2 };
                return Some(Frame::Osc(&self.bytes[2..end]));
            }
            String { osc, .. } => String {
                osc,
                escape: byte == 27,
            },
        };
        (self.at_input_boundary() && self.bytes.len() <= MAX_CONTROL)
            .then_some(Frame::Input(&self.bytes))
    }
}
