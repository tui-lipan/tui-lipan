//! Bounded DCS queries and DEC cursor restoration.
//!
//! The decoder invokes [`Perform::unhook`] for `CAN`, `SUB`, `ESC`, and `0x9C` alike, so a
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
    Decrsps,
    Continuation,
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
        if ignore {
            self.phase = DcsPhase::Idle;
            self.kind = DcsKind::Ignore;
            return;
        }
        self.kind = match (inter, action) {
            (b"$", 'q') if control::no_params(params) => DcsKind::Decrqss,
            (b"+", 'q') if control::no_params(params) => DcsKind::Xtgettcap,
            (b"=", 'p') if params.iter().eq([&[1][..]]) => DcsKind::Continuation,
            (b"$", 't') if params.iter().eq([&[1][..]]) => DcsKind::Decrsps,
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
            DcsKind::Decrqss | DcsKind::Decrsps | DcsKind::Continuation => {
                let limit = if self.kind == DcsKind::Decrsps {
                    32
                } else {
                    MAX_DECRQSS_LEN
                };
                if self.len >= limit {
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

// Only accept a single printable scalar or the empty REP register.
// The encoder lives in NativeEngine::write_continuation.
fn continuation(bytes: &[u8]) -> Option<(Option<char>, bool)> {
    let (hex, origin) = str::from_utf8(bytes)
        .ok()?
        .strip_prefix("LIPAN;")?
        .split_once(';')?;
    let origin = match origin {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    if hex == "0" {
        return Some((None, origin));
    }
    if hex.len() > 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let ch = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
    (!ch.is_control()).then_some((Some(ch), origin))
}

// VT510 DECRSPS, cursor information report (DECCIR). Accept page 1,
// default rendition and protection, ASCII G sets, no single shifts.
// Reject unsupported reports atomically, including malformed coordinates.
fn cursor_report(bytes: &[u8]) -> Option<(usize, usize, u8)> {
    fn index(s: &str) -> Option<usize> {
        if !s.as_bytes().iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(usize::from(s.parse::<u16>().ok()?.checked_sub(1)?))
    }
    let (row, rest) = str::from_utf8(bytes).ok()?.split_once(';')?;
    let (col, rest) = rest.split_once(';')?;
    let flags = rest.strip_prefix("1;@;@;")?.strip_suffix(";0;2;@;BBBB")?;
    let &[flag @ (b'@' | b'A' | b'H' | b'I')] = flags.as_bytes() else {
        return None;
    };
    Some((index(row)?, index(col)?, flag))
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
            DcsKind::Continuation => {
                if let Some((last, origin)) = continuation(&self.dcs.buf[..len]) {
                    self.last = last;
                    self.origin = origin;
                }
            }
            DcsKind::Decrsps => {
                if let Some((y, x, flags)) = cursor_report(&self.dcs.buf[..len]) {
                    self.origin = flags & 1 != 0;
                    self.position(y, x);
                    self.screen.grid.pending_wrap = flags & 8 != 0;
                    self.screen.pen.flags = 0;
                    self.screen.charsets = [false; 4];
                    self.screen.charset = 0;
                }
            }
            DcsKind::Decrqss => {
                let selector = &self.dcs.buf[..len];
                let reply = match selector {
                    b"m" => encode_sgr(&self.screen.pen),
                    b"\"q" => {
                        let protected =
                            u8::from(self.screen.pen.attrs().contains(CellAttrs::PROTECTED));
                        format!("\x1bP1$r{protected}\"q\x1b\\").into_bytes()
                    }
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
        // AX (boolean)
        b"4158" => Some(b"\x1bP1+r4158\x1b\\"),
        // XT (boolean)
        b"5854" => Some(b"\x1bP1+r5854\x1b\\"),
        // fullkbd (boolean)
        b"66756C6C6B6264" => Some(b"\x1bP1+r66756C6C6B6264\x1b\\"),
        // am (boolean)
        b"616D" => Some(b"\x1bP1+r616D\x1b\\"),
        // bce (boolean)
        b"626365" => Some(b"\x1bP1+r626365\x1b\\"),
        // xenl (boolean)
        b"78656E6C" => Some(b"\x1bP1+r78656E6C\x1b\\"),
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
        // setrgbf = "\E[38:2:%p1%d:%p2%d:%p3%dm"
        b"73657472676266" => {
            Some(b"\x1bP1+r73657472676266=5C455B33383A323A25703125643A25703225643A25703325646D\x1b\\")
        }
        // setrgbb = "\E[48:2:%p1%d:%p2%d:%p3%dm"
        b"73657472676262" => {
            Some(b"\x1bP1+r73657472676262=5C455B34383A323A25703125643A25703225643A25703325646D\x1b\\")
        }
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
        // E3 = "\x1b[3J"
        b"4533" => Some(b"\x1bP1+r4533=1B5B334A\x1b\\"),
        // BE = "\x1b[?2004h"
        b"4245" => Some(b"\x1bP1+r4245=1B5B3F3230303468\x1b\\"),
        // BD = "\x1b[?2004l"
        b"4244" => Some(b"\x1bP1+r4244=1B5B3F323030346C\x1b\\"),
        // PS = "\x1b[200~"
        b"5053" => Some(b"\x1bP1+r5053=1B5B3230307E\x1b\\"),
        // PE = "\x1b[201~"
        b"5045" => Some(b"\x1bP1+r5045=1B5B3230317E\x1b\\"),
        // fe = "\x1b[?1004h"
        b"6665" => Some(b"\x1bP1+r6665=1B5B3F3130303468\x1b\\"),
        // fd = "\x1b[?1004l"
        b"6664" => Some(b"\x1bP1+r6664=1B5B3F313030346C\x1b\\"),
        // kxIN = "\x1b[I"
        b"6B78494E" => Some(b"\x1bP1+r6B78494E=1B5B49\x1b\\"),
        // kxOUT = "\x1b[O"
        b"6B784F5554" => Some(b"\x1bP1+r6B784F5554=1B5B4F\x1b\\"),
        // XM = "\E[?1006;1000%?%p1%{1}%=%th%el%;"
        b"584D" => Some(
            b"\x1bP1+r584D=5C455B3F313030363B31303030253F257031257B317D253D25746825656C253B\x1b\\",
        ),
        // xm = "\E[<%i%p3%d;%p1%d;%p2%d;%?%p4%tM%em%;"
        b"786D" => Some(
            b"\x1bP1+r786D=5C455B3C256925703325643B25703125643B25703225643B253F25703425744D25656D253B\x1b\\",
        ),
        // sitm = "\x1b[3m"
        b"7369746D" => Some(b"\x1bP1+r7369746D=1B5B336D\x1b\\"),
        // ritm = "\x1b[23m"
        b"7269746D" => Some(b"\x1bP1+r7269746D=1B5B32336D\x1b\\"),
        // smxx = "\x1b[9m"
        b"736D7878" => Some(b"\x1bP1+r736D7878=1B5B396D\x1b\\"),
        // rmxx = "\x1b[29m"
        b"726D7878" => Some(b"\x1bP1+r726D7878=1B5B32396D\x1b\\"),
        // smcup = "\x1b[?1049h"
        b"736D637570" => Some(b"\x1bP1+r736D637570=1B5B3F3130343968\x1b\\"),
        // rmcup = "\x1b[?1049l"
        b"726D637570" => Some(b"\x1bP1+r726D637570=1B5B3F313034396C\x1b\\"),
        // u6 = "\E[%i%d;%dR"
        b"7536" => Some(b"\x1bP1+r7536=5C455B256925643B256452\x1b\\"),
        // u7 = "\x1b[6n"
        b"7537" => Some(b"\x1bP1+r7537=1B5B366E\x1b\\"),
        // u8 = "\E[?%[;0123456789]c"
        b"7538" => Some(b"\x1bP1+r7538=5C455B3F255B3B303132333435363738395D63\x1b\\"),
        // u9 = "\x1b[c"
        b"7539" => Some(b"\x1bP1+r7539=1B5B63\x1b\\"),
        // RV = "\x1b[>c"
        b"5256" => Some(b"\x1bP1+r5256=1B5B3E63\x1b\\"),
        // XR = "\x1b[>0q"
        b"5852" => Some(b"\x1bP1+r5852=1B5B3E3071\x1b\\"),
        _ => None,
    }
}
