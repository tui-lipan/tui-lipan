//! Bounded DCS query dispatch (`DECRQSS` and static allowlisted `XTGETTCAP`).
//!
//! `vte` invokes [`Perform::unhook`] for `CAN`, `SUB`, `ESC`, and `0x9C` alike, so a
//! completed payload waits in [`DcsPhase::PendingSt`] until 7-bit `ST` (`ESC \`) arrives.
//! Any other intervening dispatch discards the pending capture, preventing replies on
//! aborted or malformed DCS strings and keeping behavior split-invariant across chunks.
use super::*;
use std::fmt::Write as _;

const MAX_DECRQSS_LEN: usize = 16;
const MAX_XTGETTCAP_LEN: usize = 256;
const MAX_XTGETTCAP_KEYS: usize = 16;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum DcsPhase {
    #[default]
    Idle,
    Active,
    PendingSt,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum DcsKind {
    #[default]
    Ignore,
    Decrqss,
    Xtgettcap,
}

pub(super) struct DcsState {
    phase: DcsPhase,
    kind: DcsKind,
    buf: [u8; MAX_XTGETTCAP_LEN],
    len: usize,
    overflow: bool,
}

impl Default for DcsState {
    fn default() -> Self {
        Self {
            phase: DcsPhase::Idle,
            kind: DcsKind::Ignore,
            buf: [0; MAX_XTGETTCAP_LEN],
            len: 0,
            overflow: false,
        }
    }
}

#[cfg(feature = "terminal-images")]
impl NativeEngine {
    pub(in super::super::super) fn in_dcs_query(&self) -> bool {
        self.state.dcs.phase == DcsPhase::Active
    }
}

impl DcsState {
    #[inline]
    pub(super) fn has_pending(&self) -> bool {
        self.phase == DcsPhase::PendingSt
    }

    #[inline]
    pub(super) fn cancel_pending(&mut self) {
        if self.phase == DcsPhase::PendingSt {
            self.phase = DcsPhase::Idle;
            self.kind = DcsKind::Ignore;
            self.len = 0;
            self.overflow = false;
        }
    }

    pub(super) fn hook(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.len = 0;
        self.overflow = false;
        if ignore || !control::no_params(params) {
            self.phase = DcsPhase::Idle;
            self.kind = DcsKind::Ignore;
            return;
        }
        self.kind = match (inter, action) {
            (b"$", 'q') => DcsKind::Decrqss,
            (b"+", 'q') => DcsKind::Xtgettcap,
            _ => DcsKind::Ignore,
        };
        self.phase = if self.kind == DcsKind::Ignore {
            DcsPhase::Idle
        } else {
            DcsPhase::Active
        };
    }

    pub(super) fn put(&mut self, byte: u8) {
        if self.phase != DcsPhase::Active || self.overflow {
            return;
        }
        match self.kind {
            DcsKind::Ignore => {}
            DcsKind::Decrqss => {
                if self.len >= MAX_DECRQSS_LEN {
                    self.overflow = true;
                    return;
                }
                self.buf[self.len] = byte;
                self.len += 1;
            }
            DcsKind::Xtgettcap => {
                if self.len >= MAX_XTGETTCAP_LEN || !(byte.is_ascii_hexdigit() || byte == b';') {
                    self.overflow = true;
                    return;
                }
                self.buf[self.len] = byte.to_ascii_uppercase();
                self.len += 1;
            }
        }
    }

    pub(super) fn unhook(&mut self) {
        if self.phase == DcsPhase::Active {
            self.phase = DcsPhase::PendingSt;
        }
    }
}

impl State {
    pub(super) fn dispatch_dcs_st(&mut self, observer: &mut impl EngineObserver) {
        if self.dcs.phase != DcsPhase::PendingSt {
            return;
        }
        let kind = self.dcs.kind;
        let len = self.dcs.len;
        let overflow = self.dcs.overflow;
        self.dcs.phase = DcsPhase::Idle;
        self.dcs.kind = DcsKind::Ignore;
        self.dcs.len = 0;
        self.dcs.overflow = false;
        if overflow {
            return;
        }
        match kind {
            DcsKind::Ignore => {}
            DcsKind::Decrqss => {
                let selector = &self.dcs.buf[..len];
                let reply = match selector {
                    b"m" => encode_sgr(&self.screen.pen),
                    b" q" => encode_cursor_style(self.effective_cursor_style()),
                    b"r" => format!("\x1bP1$r{};{}r\x1b\\", self.top + 1, self.bottom).into_bytes(),
                    _ => b"\x1bP0$r\x1b\\".to_vec(),
                };
                observer.respond(reply);
            }
            DcsKind::Xtgettcap => {
                let mut payload = [0u8; MAX_XTGETTCAP_LEN];
                payload[..len].copy_from_slice(&self.dcs.buf[..len]);
                for key in payload[..len]
                    .split(|&b| b == b';')
                    .take(MAX_XTGETTCAP_KEYS)
                {
                    if let Some(reply) = xtgettcap_reply(key) {
                        observer.respond(reply.to_vec());
                    }
                }
            }
        }
    }
}

fn encode_cursor_style(style: EngineCursorStyle) -> Vec<u8> {
    let code: u8 = match (style.shape, style.blinking) {
        (
            EngineCursorShape::Block | EngineCursorShape::HollowBlock | EngineCursorShape::Hidden,
            true,
        ) => 1,
        (
            EngineCursorShape::Block | EngineCursorShape::HollowBlock | EngineCursorShape::Hidden,
            false,
        ) => 2,
        (EngineCursorShape::Underline, true) => 3,
        (EngineCursorShape::Underline, false) => 4,
        (EngineCursorShape::Beam, true) => 5,
        (EngineCursorShape::Beam, false) => 6,
    };
    format!("\x1bP1$r{code} q\x1b\\").into_bytes()
}

fn encode_sgr(pen: &Cell) -> Vec<u8> {
    let mut out = String::with_capacity(48);
    out.push_str("\x1bP1$r0");
    let attrs = pen.attrs();
    if attrs.contains(CellAttrs::BOLD) {
        out.push_str(";1");
    }
    if attrs.contains(CellAttrs::DIM) {
        out.push_str(";2");
    }
    if attrs.contains(CellAttrs::ITALIC) {
        out.push_str(";3");
    }
    if attrs.contains(CellAttrs::UNDERLINE) {
        out.push_str(";4");
    } else if attrs.contains(CellAttrs::DOUBLE_UNDERLINE) {
        out.push_str(";4:2");
    } else if attrs.contains(CellAttrs::UNDERCURL) {
        out.push_str(";4:3");
    } else if attrs.contains(CellAttrs::DOTTED_UNDERLINE) {
        out.push_str(";4:4");
    } else if attrs.contains(CellAttrs::DASHED_UNDERLINE) {
        out.push_str(";4:5");
    }
    if attrs.contains(CellAttrs::INVERSE) {
        out.push_str(";7");
    }
    if attrs.contains(CellAttrs::HIDDEN) {
        out.push_str(";8");
    }
    if attrs.contains(CellAttrs::STRIKEOUT) {
        out.push_str(";9");
    }
    append_color(&mut out, pen.fg(), false);
    append_color(&mut out, pen.bg(), true);
    if let Some(underline) = pen.underline_color() {
        append_underline_color(&mut out, underline);
    }
    out.push_str("m\x1b\\");
    out.into_bytes()
}

fn append_color(out: &mut String, color: CellColor, background: bool) {
    match color {
        CellColor::Named(named) => {
            let Some(slot) = ansi_slot(named) else {
                return;
            };
            let code = match (background, slot < 8) {
                (false, true) => 30 + slot,
                (false, false) => 90 + (slot - 8),
                (true, true) => 40 + slot,
                (true, false) => 100 + (slot - 8),
            };
            let _ = write!(out, ";{code}");
        }
        CellColor::Indexed(index) => {
            let prefix = if background { 48 } else { 38 };
            let _ = write!(out, ";{prefix}:5:{index}");
        }
        CellColor::Rgb(r, g, b) => {
            let prefix = if background { 48 } else { 38 };
            let _ = write!(out, ";{prefix}:2::{r}:{g}:{b}");
        }
    }
}

fn append_underline_color(out: &mut String, color: CellColor) {
    match color {
        CellColor::Indexed(index) => {
            let _ = write!(out, ";58:5:{index}");
        }
        CellColor::Rgb(r, g, b) => {
            let _ = write!(out, ";58:2::{r}:{g}:{b}");
        }
        CellColor::Named(_) => {}
    }
}

fn ansi_slot(named: NamedColor) -> Option<u8> {
    use NamedColor::*;
    Some(match named {
        Black => 0,
        Red => 1,
        Green => 2,
        Yellow => 3,
        Blue => 4,
        Magenta => 5,
        Cyan => 6,
        White => 7,
        BrightBlack => 8,
        BrightRed => 9,
        BrightGreen => 10,
        BrightYellow => 11,
        BrightBlue => 12,
        BrightMagenta => 13,
        BrightCyan => 14,
        BrightWhite => 15,
        _ => return None,
    })
}

/// Static allowlist of verified capabilities the native engine implements.
/// Unknown keys are silently denied so untrusted bytes are never echoed back.
fn xtgettcap_reply(upper_hex_key: &[u8]) -> Option<&'static [u8]> {
    match upper_hex_key {
        // RGB = "8"
        b"524742" => Some(b"\x1bP1+r524742=38\x1b\\"),
        // Tc (boolean)
        b"5463" => Some(b"\x1bP1+r5463\x1b\\"),
        // Su (boolean)
        b"5375" => Some(b"\x1bP1+r5375\x1b\\"),
        // colors = "256"
        b"636F6C6F7273" => Some(b"\x1bP1+r636F6C6F7273=323536\x1b\\"),
        // Co = "256"
        b"436F" => Some(b"\x1bP1+r436F=323536\x1b\\"),
        // Smulx = "\E[4:%p1%dm"
        b"536D756C78" => Some(b"\x1bP1+r536D756C78=5C455B343A25703125646D\x1b\\"),
        // Setulc = "\E[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%d%;m"
        b"536574756C63" => Some(
            b"\x1bP1+r536574756C63=5C455B35383A323A3A257031257B36353533367D252F25643A257031257B3235367D252F257B3235357D252625643A257031257B3235357D25262564253B6D\x1b\\",
        ),
        // Ss = "\E[%p1%d q"
        b"5373" => Some(b"\x1bP1+r5373=5C455B25703125642071\x1b\\"),
        // Se = "\x1b[0 q"
        b"5365" => Some(b"\x1bP1+r5365=1B5B302071\x1b\\"),
        // Ms = "\E]52;%p1%s;%p2%s\007"
        b"4D73" => Some(b"\x1bP1+r4D73=5C455D35323B25703125733B25703225735C303037\x1b\\"),
        // Sync = "\E[?2026%?%p1%{1}%-%tl%eh%;"
        b"53796E63" => Some(
            b"\x1bP1+r53796E63=5C455B3F32303236253F257031257B317D252D25746C256568253B\x1b\\",
        ),
        _ => None,
    }
}
