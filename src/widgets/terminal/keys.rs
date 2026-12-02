//! What a pane's program is sent for a key, in the encoding it asked for: the [Kitty keyboard
//! protocol], xterm's `modifyOtherKeys`, or the legacy encoding.
//!
//! [Kitty keyboard protocol]: https://sw.kovidgoyal.net/kitty/keyboard-protocol/

use crate::core::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyMods, MediaKey, ModifierKey, PhysicalKey,
};

/// The [Kitty keyboard protocol] enhancement flags a child program has pushed with `CSI > <flags> u`.
///
/// A terminal must not send the protocol's encodings until the child has asked for them, so these
/// gate [`key_event_to_bytes`].
///
/// [Kitty keyboard protocol]: https://sw.kovidgoyal.net/kitty/keyboard-protocol/
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KittyKeyboardFlags {
    /// Bit 1. Keys with no unambiguous legacy encoding are reported as `CSI <codepoint>;<mod> u`,
    /// and a lone `Esc` becomes `CSI 27 u` so it cannot be confused with an escape sequence.
    pub disambiguate_escape_codes: bool,
    /// Bit 2. Key repeat and release events are reported.
    pub report_event_types: bool,
    /// Bit 4. The shifted key and the key on a US layout accompany each report.
    pub report_alternate_keys: bool,
    /// Bit 8. Every key, including plain text, modifiers and lock keys, is reported as an escape
    /// code.
    pub report_all_keys_as_escape_codes: bool,
    /// Bit 16. The text a key typed accompanies each report made under bit 8.
    pub report_associated_text: bool,
}

impl KittyKeyboardFlags {
    /// Whether the child has negotiated any part of the protocol.
    pub fn any(&self) -> bool {
        self.bits() != 0
    }

    /// The flags as the protocol's bits.
    pub fn bits(&self) -> u8 {
        u8::from(self.disambiguate_escape_codes)
            | u8::from(self.report_event_types) << 1
            | u8::from(self.report_alternate_keys) << 2
            | u8::from(self.report_all_keys_as_escape_codes) << 3
            | u8::from(self.report_associated_text) << 4
    }

    /// The flags the protocol's `bits` name. Unknown bits are ignored.
    pub fn from_bits(bits: u8) -> Self {
        Self {
            disambiguate_escape_codes: bits & 1 != 0,
            report_event_types: bits & 2 != 0,
            report_alternate_keys: bits & 4 != 0,
            report_all_keys_as_escape_codes: bits & 8 != 0,
            report_associated_text: bits & 16 != 0,
        }
    }
}

/// xterm's `modifyOtherKeys` level, set by a child with `CSI > 4 ; <level> m`.
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModifyOtherKeys {
    /// Keys are sent in the legacy encoding.
    #[default]
    Off,
    /// Modified keys the legacy encoding cannot tell apart, such as `Ctrl+1` or `Ctrl+Shift+A`,
    /// are sent as `CSI 27 ; <mod> ; <codepoint> ~`.
    Level1,
    /// Every key that types text with Ctrl or Alt, or with Shift where xterm sends it so (letters,
    /// ``@[\\]^_`{|}~`` and Space), and `Enter`, `Tab`, `Backspace` and `Esc` with a modifier, is
    /// sent as `CSI 27 ; <mod> ; <codepoint> ~`.
    Level2,
}

/// Input-affecting modes the child program has turned on.
///
/// The child requests these with `CSI ? <n> h` / `CSI ? <n> l` (DEC private modes), `ESC =` /
/// `ESC >` (the keypad), `CSI > <n> u` (the Kitty keyboard protocol) and `CSI > 4 ; <n> m`
/// (`modifyOtherKeys`), and they change what bytes a key press or a paste must produce.
/// `TerminalScreen` tracks them and publishes them on
/// [`TerminalRenderSnapshot`](crate::widgets::TerminalRenderSnapshot), the same way it publishes
/// [`MouseModeState`](crate::widgets::MouseModeState). Pass [`TerminalKeyModes::default()`] when no
/// child has spoken yet.
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalKeyModes {
    /// DECCKM (`CSI ? 1 h`): unmodified cursor keys are introduced by `SS3` (`ESC O`) instead of
    /// `CSI` (`ESC [`). Modified cursor keys always stay on the `CSI` form.
    pub app_cursor: bool,
    /// DECKPAM (`ESC =`): with Num Lock off, the keypad's operator keys and `Enter` send `SS3`
    /// sequences instead of what they type.
    pub app_keypad: bool,
    /// Bracketed paste (`CSI ? 2004 h`): pasted text is wrapped in `CSI 200~` / `CSI 201~` so the
    /// child can tell it apart from typing. When off, pasting the wrapper would insert its literal
    /// bytes into the child's input.
    pub bracketed_paste: bool,
    /// Kitty keyboard protocol flags the child pushed with `CSI > <flags> u`.
    pub kitty_keyboard: KittyKeyboardFlags,
    /// xterm's `modifyOtherKeys` level. The Kitty protocol, when on, takes precedence.
    pub modify_other_keys: ModifyOtherKeys,
}

/// Encode a framework `KeyEvent` into terminal bytes.
///
/// `modes` carries the modes the child has negotiated; see [`TerminalKeyModes`]. Returns `None`
/// when the key has no encoding the child would understand, which leaves the caller free to route
/// it elsewhere: releases, repeats' kinds and modifiers on their own reach a child only through the
/// Kitty protocol's flags that ask for them.
///
/// A key's text, when the host reports one, is what a child gets for a key that types: composed
/// and AltGr characters arrive as typed. Chords like `Ctrl+1` have no legacy encoding at all and can
/// only be delivered once the child has negotiated the Kitty protocol or `modifyOtherKeys`; until
/// then they return `None` rather than being flattened onto some other key's bytes.
///
/// In the legacy encoding `Ctrl+Shift+C` produces `0x03` (SIGINT) exactly like `Ctrl+C`, because a
/// control code has no shift bit. The `Terminal` widget never reaches this path for that chord: the
/// clipboard preflight consumes it first. Direct callers must do the same.
pub fn key_event_to_bytes(key: KeyEvent, modes: TerminalKeyModes) -> Option<Vec<u8>> {
    if modes.kitty_keyboard.any() {
        return kitty::encode(&key, modes);
    }
    legacy::encode(&key, modes)
}

/// The text a key typed, when it typed any: what the host reported, or the character of a
/// `Char` key with no modifier that turns it into a shortcut.
fn typed_text(key: &KeyEvent) -> Option<String> {
    if !key.text.is_empty() {
        let text = key.text.as_str();
        return (!text.chars().any(char::is_control)).then(|| text.to_owned());
    }
    match key.code {
        KeyCode::Char(ch)
            if !ch.is_control()
                && !key.mods.ctrl
                && !key.mods.alt
                && !key.mods.super_key
                && !key.mods.hyper
                && !key.mods.meta =>
        {
            Some(ch.to_string())
        }
        _ => None,
    }
}

/// Whether the key is on the numeric keypad.
fn keypad(key: &KeyEvent) -> Option<PhysicalKey> {
    use PhysicalKey as P;
    key.physical.filter(|physical| {
        matches!(
            physical,
            P::Numpad0
                | P::Numpad1
                | P::Numpad2
                | P::Numpad3
                | P::Numpad4
                | P::Numpad5
                | P::Numpad6
                | P::Numpad7
                | P::Numpad8
                | P::Numpad9
                | P::NumpadAdd
                | P::NumpadComma
                | P::NumpadDecimal
                | P::NumpadDivide
                | P::NumpadEnter
                | P::NumpadEqual
                | P::NumpadMultiply
                | P::NumpadSubtract
        )
    })
}

/// The xterm modifier parameter: `1 + shift + 2·alt + 4·ctrl + 8·super`, so Shift=2, Alt=3,
/// Ctrl=5, Ctrl+Shift=6, and so on.
fn xterm_modifier_param(mods: KeyMods) -> u8 {
    1 + u8::from(mods.shift)
        + 2 * u8::from(mods.alt)
        + 4 * u8::from(mods.ctrl)
        + 8 * u8::from(mods.super_key)
}

/// The parameter number for a function key in the `CSI <num> ~` scheme (F1→11 … F20→34),
/// matching the unmodified encoding. `None` for out-of-range function keys.
fn f_key_number(n: u8) -> Option<u8> {
    Some(match n {
        1 => 11,
        2 => 12,
        3 => 13,
        4 => 14,
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        13 => 25,
        14 => 26,
        15 => 28,
        16 => 29,
        17 => 31,
        18 => 32,
        19 => 33,
        20 => 34,
        _ => return None,
    })
}

mod legacy {
    use super::{
        KeyCode, KeyEvent, KeyEventKind, KeyMods, ModifyOtherKeys, PhysicalKey, TerminalKeyModes,
        f_key_number, keypad, typed_text, xterm_modifier_param,
    };

    pub(super) fn encode(key: &KeyEvent, modes: TerminalKeyModes) -> Option<Vec<u8>> {
        if key.kind == KeyEventKind::Release
            || (!key.code.is_dispatched() && typed_text(key).is_none())
        {
            return None;
        }
        // Super, Hyper and Meta have no representation in these encodings. Forwarding the
        // unmodified key would type a character the user never asked for (Super+C inserting a
        // literal `c`), so drop it and let the chord bubble to the app instead.
        if key.mods.super_key || key.mods.hyper || key.mods.meta {
            return None;
        }
        if modes.app_keypad
            && !key.locks.num_lock
            && key.mods.is_empty()
            && let Some(bytes) = application_keypad(key)
        {
            return Some(bytes);
        }
        // The keypad types what it types whatever Ctrl and Alt are.
        if keypad(key).is_some() {
            match key.code {
                KeyCode::Char(ch) => return Some(ch.to_string().into_bytes()),
                KeyCode::Enter => return Some(vec![b'\r']),
                _ => {}
            }
        }
        if modes.modify_other_keys != ModifyOtherKeys::Off
            && let Some(bytes) = modify_other_keys(key, modes.modify_other_keys)
        {
            return Some(bytes);
        }
        if !key.mods.alt
            && let Some(text) = typed_text(key)
        {
            return Some(text.into_bytes());
        }
        if let Some(bytes) = modified_special_key_bytes(key.code, key.mods) {
            return Some(bytes);
        }

        // Ctrl+Backspace has no native PTY encoding, so a terminal has to pick a sequence for it.
        // Emit `ESC DEL` - readline's `backward-kill-word` and the same bytes as Alt+Backspace - so
        // "delete the previous word" works out of the box in shells and line editors, instead of
        // collapsing to a bare Backspace (`DEL`) that only deletes a single character. A child
        // that negotiated the Kitty protocol gets `CSI 127;5 u` instead.
        if key.mods.ctrl && key.code == KeyCode::Backspace {
            return Some(vec![0x1b, 0x7f]);
        }

        let mut bytes = match key.code {
            KeyCode::Char(ch) => {
                if key.mods.ctrl {
                    // Ctrl+C is SIGINT on any layout: a key that types no Latin letter takes the
                    // control code of the key a US layout has in its place.
                    let base = key.physical.and_then(PhysicalKey::us_char);
                    vec![ctrl_char(ch).or_else(|| base.and_then(ctrl_char))?]
                } else {
                    ch.to_string().into_bytes()
                }
            }
            KeyCode::Enter => vec![b'\r'],
            KeyCode::Tab => vec![b'\t'],
            KeyCode::BackTab => b"\x1b[Z".to_vec(),
            KeyCode::Backspace => vec![0x7f],
            KeyCode::Esc => vec![0x1b],
            KeyCode::Up => cursor_key_bytes(b'A', modes),
            KeyCode::Down => cursor_key_bytes(b'B', modes),
            KeyCode::Right => cursor_key_bytes(b'C', modes),
            KeyCode::Left => cursor_key_bytes(b'D', modes),
            KeyCode::Home => cursor_key_bytes(b'H', modes),
            KeyCode::End => cursor_key_bytes(b'F', modes),
            KeyCode::PageUp => b"\x1b[5~".to_vec(),
            KeyCode::PageDown => b"\x1b[6~".to_vec(),
            KeyCode::Insert => b"\x1b[2~".to_vec(),
            KeyCode::Delete => b"\x1b[3~".to_vec(),
            KeyCode::F(n @ 1..=4) => vec![0x1b, b'O', b'P' + (n - 1)],
            KeyCode::F(n) => format!("\x1b[{}~", f_key_number(n)?).into_bytes(),
            _ => return None,
        };

        if key.mods.alt {
            bytes.insert(0, 0x1b);
        }
        Some(bytes)
    }

    /// The `SS3` sequence a keypad key sends in DECKPAM with Num Lock off, for the keys that type
    /// whatever Num Lock is.
    fn application_keypad(key: &KeyEvent) -> Option<Vec<u8>> {
        use PhysicalKey as P;
        let last = match keypad(key)? {
            P::NumpadEnter => b'M',
            P::NumpadMultiply => b'j',
            P::NumpadAdd => b'k',
            P::NumpadComma => b'l',
            P::NumpadSubtract => b'm',
            P::NumpadDivide => b'o',
            P::NumpadEqual => b'X',
            _ => return None,
        };
        Some(vec![0x1b, b'O', last])
    }

    /// `CSI 27 ; <mod> ; <codepoint> ~` for a key `level` modifies.
    fn modify_other_keys(key: &KeyEvent, level: ModifyOtherKeys) -> Option<Vec<u8>> {
        let mods = key.mods;
        let codepoint = match key.code {
            KeyCode::Char(ch) => ch as u32,
            KeyCode::Enter => 13,
            KeyCode::Tab => 9,
            KeyCode::BackTab => 9,
            KeyCode::Backspace => 127,
            KeyCode::Esc => 27,
            _ => return None,
        };
        let mods = KeyMods {
            shift: mods.shift || key.code == KeyCode::BackTab,
            ..mods
        };
        // As xterm: any modifier but Shift, or Shift with a letter, `@[\\]^_` or a space, which
        // xterm treats as control input.
        let modified = mods.ctrl
            || mods.alt
            || (mods.shift
                && match key.code {
                    KeyCode::Char(ch) => ch == ' ' || ('\u{40}'..='\u{7f}').contains(&ch),
                    _ => true,
                });
        if !modified {
            return None;
        }
        if level == ModifyOtherKeys::Level1 && legacy_is_distinct(key.code, mods) {
            return None;
        }
        Some(format!("\x1b[27;{};{codepoint}~", xterm_modifier_param(mods)).into_bytes())
    }

    /// Whether the legacy encoding already tells this chord apart, so `modifyOtherKeys` level 1
    /// leaves it alone: Ctrl with a letter or a control-code character, Alt alone with a character,
    /// and Shift+Tab.
    fn legacy_is_distinct(code: KeyCode, mods: KeyMods) -> bool {
        match code {
            KeyCode::Char(ch) => {
                if mods.ctrl && !mods.shift {
                    ctrl_char(ch).is_some()
                } else {
                    !mods.ctrl && mods.alt
                }
            }
            KeyCode::BackTab => mods == KeyMods::SHIFT,
            _ => false,
        }
    }

    /// An unmodified cursor key, introduced by `SS3` when the child has set DECCKM and by `CSI`
    /// otherwise. ncurses emits `smkx` (`ESC [ ? 1 h ESC =`) on startup and then matches arrows
    /// against terminfo's `kcuu1=\EOA`, so a child in application mode expects `ESC O A`.
    fn cursor_key_bytes(final_byte: u8, modes: TerminalKeyModes) -> Vec<u8> {
        let introducer: &[u8] = if modes.app_cursor { b"\x1bO" } else { b"\x1b[" };
        let mut bytes = Vec::with_capacity(3);
        bytes.extend_from_slice(introducer);
        bytes.push(final_byte);
        bytes
    }

    /// Whether Shift is the only modifier on a key that a terminal emulator conventionally handles
    /// itself: Shift+Insert pastes, Shift+PageUp/PageDown page the scrollback.
    ///
    /// The `Terminal` widget forwards those keys to the child rather than consuming them (its
    /// scrollback is driven by the wheel and `on_scroll_to`), so encoding them as
    /// `CSI <num> ; 2 ~` would hand the child a sequence it does not recognize and turn the key
    /// into a no-op. Keep the unmodified form so the child still pages and pastes.
    fn shift_reserved_by_emulator(code: KeyCode, mods: KeyMods) -> bool {
        mods.shift
            && !mods.ctrl
            && !mods.alt
            && matches!(code, KeyCode::Insert | KeyCode::PageUp | KeyCode::PageDown)
    }

    /// Encode a cursor, navigation, or function key that carries a modifier into its xterm
    /// parameterized CSI form: `CSI 1 ; <mod> <letter>` for the arrows, Home/End and F1-F4,
    /// `CSI <num> ; <mod> ~` for the tilde keys. Without this a modified key like Ctrl+Left would
    /// collapse to a bare Left and lose word-wise motion in TUIs (readline, editors).
    ///
    /// Returns `None`, leaving the caller to fall back on the plain encoding, when the key has no
    /// parameterized form (`Char`, `Enter`, …) or no modifier, and for the Shift-only keys an
    /// emulator normally reserves. F3 takes the tilde form, since `CSI 1 ; <mod> R` is a cursor
    /// position report.
    fn modified_special_key_bytes(code: KeyCode, mods: KeyMods) -> Option<Vec<u8>> {
        if (!mods.ctrl && !mods.shift && !mods.alt) || shift_reserved_by_emulator(code, mods) {
            return None;
        }

        let m = xterm_modifier_param(mods);
        let seq = match code {
            KeyCode::Up => format!("\x1b[1;{m}A"),
            KeyCode::Down => format!("\x1b[1;{m}B"),
            KeyCode::Right => format!("\x1b[1;{m}C"),
            KeyCode::Left => format!("\x1b[1;{m}D"),
            KeyCode::Home => format!("\x1b[1;{m}H"),
            KeyCode::End => format!("\x1b[1;{m}F"),
            KeyCode::Insert => format!("\x1b[2;{m}~"),
            KeyCode::Delete => format!("\x1b[3;{m}~"),
            KeyCode::PageUp => format!("\x1b[5;{m}~"),
            KeyCode::PageDown => format!("\x1b[6;{m}~"),
            KeyCode::F(3) => format!("\x1b[13;{m}~"),
            KeyCode::F(n @ 1..=4) => format!("\x1b[1;{m}{}", char::from(b'P' + (n - 1))),
            KeyCode::F(n) => format!("\x1b[{};{m}~", f_key_number(n)?),
            _ => return None,
        };
        Some(seq.into_bytes())
    }

    /// The C0 control code a `Ctrl+<char>` chord produces, or `None` when the chord has no control
    /// code (`Ctrl+1`, `Ctrl+;`, …) and should be left for the app to handle.
    pub(super) fn ctrl_char(ch: char) -> Option<u8> {
        if ch.is_ascii_alphabetic() {
            return Some((ch.to_ascii_uppercase() as u8) - b'@');
        }

        Some(match ch {
            ' ' | '@' => 0x00,
            '[' => 0x1b,
            '\\' => 0x1c,
            ']' => 0x1d,
            '^' => 0x1e,
            // US. Readline binds it to `undo`, and `/` reaches it without Shift on most layouts.
            '_' | '/' => 0x1f,
            '?' => 0x7f,
            // xterm's digit aliases, for the control codes whose named key needs Shift.
            '2' => 0x00,
            '3' => 0x1b,
            '4' => 0x1c,
            '5' => 0x1d,
            '6' => 0x1e,
            '7' => 0x1f,
            '8' => 0x7f,
            _ => return None,
        })
    }
}

mod kitty {
    use std::fmt::Write as _;

    use super::{
        KeyCode, KeyEvent, KeyEventKind, MediaKey, ModifierKey, PhysicalKey, TerminalKeyModes,
        keypad, typed_text,
    };

    /// How the protocol names a key: a number and the final byte of its sequence.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Functional {
        number: u32,
        last: u8,
    }

    const fn u(number: u32) -> Functional {
        Functional { number, last: b'u' }
    }

    const fn tilde(number: u32) -> Functional {
        Functional { number, last: b'~' }
    }

    const fn letter(last: u8) -> Functional {
        Functional { number: 1, last }
    }

    pub(super) fn encode(key: &KeyEvent, modes: TerminalKeyModes) -> Option<Vec<u8>> {
        let flags = modes.kitty_keyboard;
        let all = flags.report_all_keys_as_escape_codes;
        let release = key.kind == KeyEventKind::Release;
        let keypad_key = keypad(key);
        let legacy_byte = match (keypad_key, key.code) {
            (None, KeyCode::Enter) => Some(b'\r'),
            (None, KeyCode::Tab) => Some(b'\t'),
            (None, KeyCode::Backspace) => Some(0x7f),
            _ => None,
        };
        let legacy_key = keypad_key.is_none()
            && matches!(
                key.code,
                KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Backspace
            );
        // Enter, Tab and Backspace are released unseen unless every key is reported.
        if release && (!flags.report_event_types || (!all && legacy_key)) {
            return None;
        }
        let text = typed_text(key);
        let binding_empty = !key.mods.ctrl
            && !key.mods.alt
            && !key.mods.super_key
            && !key.mods.hyper
            && !key.mods.meta
            && (!key.mods.shift || shift_consumed(key, text.as_deref()));

        if !all && binding_empty {
            // Enter, Tab and Backspace keep their bytes, so a shell stays usable after a program
            // that set the protocol crashed without resetting it.
            if let Some(byte) = legacy_byte {
                return Some(vec![byte]);
            }
            // Text goes as text, and its release as an escape code.
            if let Some(text) = &text
                && !release
            {
                return Some(text.clone().into_bytes());
            }
        }

        let (functional, text_key) = match functional(key, keypad_key) {
            Some(functional) => (functional, false),
            None => match text_key_code(key) {
                Some(code) => (u(code), true),
                // Text no key names, as composed text, goes as it is.
                None => return text.filter(|_| !release).map(String::into_bytes),
            },
        };
        // Modifiers and the lock keys they act as are told only when every key is.
        if !all
            && matches!(
                key.code,
                KeyCode::Modifier(_) | KeyCode::CapsLock | KeyCode::NumLock
            )
        {
            return None;
        }

        let mods = 1
            + u32::from(key.mods.shift || key.code == KeyCode::BackTab)
            + 2 * u32::from(key.mods.alt)
            + 4 * u32::from(key.mods.ctrl)
            + 8 * u32::from(key.mods.super_key)
            + 16 * u32::from(key.mods.hyper)
            + 32 * u32::from(key.mods.meta)
            + 64 * u32::from(key.locks.caps_lock)
            + 128 * u32::from(key.locks.num_lock);
        let event = match key.kind {
            KeyEventKind::Press => None,
            _ if !flags.report_event_types => None,
            KeyEventKind::Repeat => Some(2),
            KeyEventKind::Release => Some(3),
        };

        let mut seq = String::from("\x1b[");
        if functional.last != b'u' && functional.last != b'~' {
            if mods != 1 || event.is_some() {
                let _ = write!(seq, "1;{mods}");
                if let Some(event) = event {
                    let _ = write!(seq, ":{event}");
                }
            }
            seq.push(char::from(functional.last));
            return Some(seq.into_bytes());
        }

        let _ = write!(seq, "{}", functional.number);
        if flags.report_alternate_keys
            && (text_key || functional.number > 0x7f)
            && let Some((shifted, base)) = alternate_keys(key, functional.number, text.as_deref())
        {
            if let Some(shifted) = shifted {
                let _ = write!(seq, ":{shifted}");
            }
            if let Some(base) = base {
                let _ = write!(seq, "{}{base}", if shifted.is_some() { ":" } else { "::" });
            }
        }
        let mut wrote_mods = false;
        if mods != 1 || event.is_some() {
            let _ = write!(seq, ";{mods}");
            if let Some(event) = event {
                let _ = write!(seq, ":{event}");
            }
            wrote_mods = true;
        }
        let text_allowed = !key.mods.alt
            && !key.mods.ctrl
            && !key.mods.super_key
            && !key.mods.hyper
            && !key.mods.meta;
        if flags.report_associated_text
            && !release
            && text_allowed
            && let Some(text) = &text
        {
            seq.push_str(if wrote_mods { ";" } else { ";;" });
            for (index, ch) in text.chars().enumerate() {
                if index > 0 {
                    seq.push(':');
                }
                let _ = write!(seq, "{}", ch as u32);
            }
        }
        seq.push(char::from(functional.last));
        Some(seq.into_bytes())
    }

    /// Whether Shift was used up typing `text`, as for `A` or `!`, so it does not make the key a
    /// shortcut. Shift with a key that types the same either way, as Space, is not.
    fn shift_consumed(key: &KeyEvent, text: Option<&str>) -> bool {
        let Some(typed) = text.and_then(|text| text.chars().next()) else {
            return false;
        };
        match key.unshifted {
            Some(unshifted) => unshifted != typed,
            None => typed != ' ',
        }
    }

    /// The shifted key, when Shift is held and changes it, and the key a US layout has in the
    /// same place, when that differs from `number` and from what was typed.
    fn alternate_keys(
        key: &KeyEvent,
        number: u32,
        text: Option<&str>,
    ) -> Option<(Option<u32>, Option<u32>)> {
        // A shortcut types nothing, and its key is what it would have typed.
        let typed = match (text, key.code) {
            (Some(text), _) => text.to_owned(),
            (None, KeyCode::Char(ch)) => ch.to_string(),
            (None, _) => String::new(),
        };
        let mut typed = typed.chars();
        let first = typed.next().map(|ch| ch as u32);
        let single = typed.next().is_none();
        let shifted = first.filter(|&first| key.mods.shift && first != number);
        let base = key
            .physical
            .and_then(PhysicalKey::us_char)
            .map(|ch| ch as u32)
            .filter(|&base| base != number && (first.is_none() || (first != Some(base) && single)));
        (shifted.is_some() || base.is_some()).then_some((shifted, base))
    }

    /// The code of a key that types: what it types without Shift, in lower case.
    fn text_key_code(key: &KeyEvent) -> Option<u32> {
        let ch = match (key.unshifted, key.code) {
            (Some(unshifted), _) => unshifted,
            (None, KeyCode::Char(ch)) => ch,
            (None, _) => return None,
        };
        Some(ch.to_lowercase().next().unwrap_or(ch) as u32)
    }

    /// The protocol's name for a key that does not type: its legacy sequence's number and final
    /// byte, or a private-use code point with `u`.
    fn functional(key: &KeyEvent, keypad_key: Option<PhysicalKey>) -> Option<Functional> {
        if let Some(physical) = keypad_key {
            return Some(keypad_functional(physical, key.code));
        }
        if key.physical == Some(PhysicalKey::Numpad5) && key.code == KeyCode::Unidentified {
            return Some(letter(b'E'));
        }
        Some(match key.code {
            KeyCode::Char(_) => return None,
            KeyCode::Esc => u(27),
            KeyCode::Enter => u(13),
            KeyCode::Tab | KeyCode::BackTab => u(9),
            KeyCode::Backspace => u(127),
            KeyCode::Insert => tilde(2),
            KeyCode::Delete => tilde(3),
            KeyCode::Left => letter(b'D'),
            KeyCode::Right => letter(b'C'),
            KeyCode::Up => letter(b'A'),
            KeyCode::Down => letter(b'B'),
            KeyCode::PageUp => tilde(5),
            KeyCode::PageDown => tilde(6),
            KeyCode::Home => letter(b'H'),
            KeyCode::End => letter(b'F'),
            KeyCode::CapsLock => u(57358),
            KeyCode::ScrollLock => u(57359),
            KeyCode::NumLock => u(57360),
            KeyCode::PrintScreen => u(57361),
            KeyCode::Pause => u(57362),
            KeyCode::Menu => u(57363),
            KeyCode::F(1) => letter(b'P'),
            KeyCode::F(2) => letter(b'Q'),
            KeyCode::F(3) => tilde(13),
            KeyCode::F(4) => letter(b'S'),
            KeyCode::F(n @ 5..=12) => tilde(u32::from(super::f_key_number(n)?)),
            KeyCode::F(n @ 13..=35) => u(57376 + u32::from(n - 13)),
            KeyCode::F(_) => return None,
            KeyCode::Media(media) => u(57428 + media_offset(media)),
            KeyCode::Modifier(modifier) => u(57441 + modifier_offset(modifier)),
            KeyCode::Unidentified => return None,
        })
    }

    fn keypad_functional(physical: PhysicalKey, code: KeyCode) -> Functional {
        use PhysicalKey as P;
        // With Num Lock off the digits move the cursor.
        match code {
            KeyCode::Left => return u(57417),
            KeyCode::Right => return u(57418),
            KeyCode::Up => return u(57419),
            KeyCode::Down => return u(57420),
            KeyCode::PageUp => return u(57421),
            KeyCode::PageDown => return u(57422),
            KeyCode::Home => return u(57423),
            KeyCode::End => return u(57424),
            KeyCode::Insert => return u(57425),
            KeyCode::Delete => return u(57426),
            KeyCode::Unidentified if physical == P::Numpad5 => return u(57427),
            _ => {}
        }
        u(match physical {
            P::Numpad0 => 57399,
            P::Numpad1 => 57400,
            P::Numpad2 => 57401,
            P::Numpad3 => 57402,
            P::Numpad4 => 57403,
            P::Numpad5 => 57404,
            P::Numpad6 => 57405,
            P::Numpad7 => 57406,
            P::Numpad8 => 57407,
            P::Numpad9 => 57408,
            P::NumpadDecimal => 57409,
            P::NumpadDivide => 57410,
            P::NumpadMultiply => 57411,
            P::NumpadSubtract => 57412,
            P::NumpadAdd => 57413,
            P::NumpadEnter => 57414,
            P::NumpadEqual => 57415,
            _ => 57416,
        })
    }

    const fn media_offset(media: MediaKey) -> u32 {
        match media {
            MediaKey::Play => 0,
            MediaKey::Pause => 1,
            MediaKey::PlayPause => 2,
            MediaKey::Reverse => 3,
            MediaKey::Stop => 4,
            MediaKey::FastForward => 5,
            MediaKey::Rewind => 6,
            MediaKey::TrackNext => 7,
            MediaKey::TrackPrevious => 8,
            MediaKey::Record => 9,
            MediaKey::LowerVolume => 10,
            MediaKey::RaiseVolume => 11,
            MediaKey::MuteVolume => 12,
        }
    }

    const fn modifier_offset(modifier: ModifierKey) -> u32 {
        match modifier {
            ModifierKey::LeftShift => 0,
            ModifierKey::LeftControl => 1,
            ModifierKey::LeftAlt => 2,
            ModifierKey::LeftSuper => 3,
            ModifierKey::LeftHyper => 4,
            ModifierKey::LeftMeta => 5,
            ModifierKey::RightShift => 6,
            ModifierKey::RightControl => 7,
            ModifierKey::RightAlt => 8,
            ModifierKey::RightSuper => 9,
            ModifierKey::RightHyper => 10,
            ModifierKey::RightMeta => 11,
            ModifierKey::AltGraph => 12,
            ModifierKey::IsoLevel5Shift => 13,
        }
    }
}

/// Encodes keys for one terminal program and tracks the presses it was given.
///
/// Call this after application shortcuts and modes have consumed their keys. Use one encoder
/// per program, including when broadcasting to several panes. Pass the current input modes
/// each time and replace the encoder with a fresh one when the program is replaced.
#[derive(Clone, Debug, Default)]
pub struct TerminalKeyEncoder(Vec<(Option<PhysicalKey>, KeyCode)>);

impl TerminalKeyEncoder {
    /// Encode a key the program can receive in `modes`. A repeat or release is sent only
    /// after a press of that key produced input.
    pub fn encode(&mut self, key: KeyEvent, modes: TerminalKeyModes) -> Option<Vec<u8>> {
        let bytes = key_event_to_bytes(key, modes);
        if key.kind == KeyEventKind::Release {
            let was_pressed = self.admit(&key);
            return bytes.filter(|_| was_pressed);
        }
        let bytes = bytes?;
        self.admit(&key).then_some(bytes)
    }

    fn admit(&mut self, key: &KeyEvent) -> bool {
        let identity = match key.physical {
            Some(physical) => (Some(physical), KeyCode::Unidentified),
            None => (None, Self::unshifted(key.code)),
        };
        let held = self.0.iter().position(|pressed| *pressed == identity);
        match (key.kind, held) {
            (KeyEventKind::Press, None) => {
                self.0.push(identity);
                true
            }
            (KeyEventKind::Press | KeyEventKind::Repeat, Some(_)) => true,
            (KeyEventKind::Release, Some(index)) => {
                self.0.swap_remove(index);
                true
            }
            (KeyEventKind::Repeat | KeyEventKind::Release, None) => false,
        }
    }

    /// A key without what Shift did to it, so Shift let go before the key still matches.
    fn unshifted(code: KeyCode) -> KeyCode {
        match code {
            KeyCode::Char(ch) => KeyCode::Char(ch.to_lowercase().next().unwrap_or(ch)),
            KeyCode::BackTab => KeyCode::Tab,
            code => code,
        }
    }
}

/// Follows the `modifyOtherKeys` level a child sets with xterm's `CSI > 4 ; <level> m`, which the
/// terminal engines do not keep. Sequences may be split across reads; strings are skipped.
#[derive(Clone, Debug, Default)]
pub(crate) struct ModifyOtherKeysScanner {
    level: ModifyOtherKeys,
    state: ScanState,
    params: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Escape,
    Csi,
    String,
    StringEscape,
}

impl ModifyOtherKeysScanner {
    /// Longest parameter run kept; anything longer is no `XTMODKEYS`.
    const MAX_PARAMS: usize = 16;

    pub(crate) fn level(&self) -> ModifyOtherKeys {
        self.level
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn scan(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state = match (self.state, byte) {
                (ScanState::String, 0x07) => ScanState::Ground,
                (ScanState::String, 0x1b) => ScanState::StringEscape,
                (ScanState::String, _) => ScanState::String,
                (ScanState::StringEscape, b'\\') => ScanState::Ground,
                (ScanState::StringEscape, _) => ScanState::String,
                (_, 0x1b) => ScanState::Escape,
                (ScanState::Escape, b'[') => {
                    self.params.clear();
                    ScanState::Csi
                }
                (ScanState::Escape, b']' | b'P' | b'_' | b'^' | b'X') => ScanState::String,
                (ScanState::Escape, b'c') => {
                    self.level = ModifyOtherKeys::Off;
                    ScanState::Ground
                }
                (ScanState::Csi, 0x20..=0x3f) => {
                    if self.params.len() < Self::MAX_PARAMS {
                        self.params.push(byte);
                    }
                    ScanState::Csi
                }
                (ScanState::Csi, 0x40..=0x7e) => {
                    self.finish(byte);
                    ScanState::Ground
                }
                (ScanState::Csi, 0x18 | 0x1a) => ScanState::Ground,
                (ScanState::Csi, _) => ScanState::Csi,
                _ => ScanState::Ground,
            };
        }
    }

    fn finish(&mut self, last: u8) {
        let Some(params) = self.params.strip_prefix(b">") else {
            return;
        };
        let mut fields = params.split(|&byte| byte == b';');
        let resource = fields.next().unwrap_or_default();
        let value = fields.next();
        match (last, resource, value) {
            // `CSI > m` and `CSI > 4 m` restore the initial level; `CSI > 4 n` turns it off.
            (b'm', b"" | b"4", None) | (b'n', b"4", _) => self.level = ModifyOtherKeys::Off,
            (b'm', b"4", Some(value)) => {
                self.level = match value {
                    b"" | b"0" => ModifyOtherKeys::Off,
                    b"1" => ModifyOtherKeys::Level1,
                    _ => ModifyOtherKeys::Level2,
                }
            }
            _ => {}
        }
    }
}

#[cfg(all(test, feature = "terminal-ghostty"))]
mod ghostty_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{KeyLocks, KeyText};

    fn kitty(bits: u8) -> TerminalKeyModes {
        TerminalKeyModes {
            kitty_keyboard: KittyKeyboardFlags::from_bits(bits),
            ..TerminalKeyModes::default()
        }
    }

    fn char_key(physical: PhysicalKey, code: char, unshifted: char, mods: KeyMods) -> KeyEvent {
        let shortcut = mods.ctrl || mods.alt || mods.super_key;
        KeyEvent::new(KeyCode::Char(code), mods)
            .with_physical(Some(physical))
            .with_unshifted(Some(unshifted))
            .with_text(if shortcut {
                KeyText::EMPTY
            } else {
                KeyText::from_char(code)
            })
    }

    fn encode(key: KeyEvent, modes: TerminalKeyModes) -> String {
        String::from_utf8(key_event_to_bytes(key, modes).unwrap_or_default()).unwrap()
    }

    /// The examples of the Kitty keyboard protocol's specification.
    #[test]
    fn kitty_protocol_follows_its_specification() {
        let a = char_key(PhysicalKey::KeyA, 'a', 'a', KeyMods::NONE);
        let shift_a = char_key(PhysicalKey::KeyA, 'A', 'a', KeyMods::SHIFT);
        let ctrl_a = char_key(PhysicalKey::KeyA, 'a', 'a', KeyMods::CTRL);
        let release = KeyEventKind::Release;
        for (key, bits, expected) in [
            (a, 1, "a"),
            (shift_a, 1, "A"),
            (ctrl_a, 1, "\x1b[97;5u"),
            (KeyEvent::new(KeyCode::Esc, KeyMods::NONE), 1, "\x1b[27u"),
            (KeyEvent::new(KeyCode::Enter, KeyMods::NONE), 1, "\r"),
            (
                KeyEvent::new(KeyCode::Enter, KeyMods::SHIFT),
                1,
                "\x1b[13;2u",
            ),
            (
                KeyEvent::new(KeyCode::BackTab, KeyMods::SHIFT),
                1,
                "\x1b[9;2u",
            ),
            (KeyEvent::new(KeyCode::F(1), KeyMods::CTRL), 1, "\x1b[1;5P"),
            (
                KeyEvent::new(KeyCode::F(3), KeyMods::SHIFT),
                1,
                "\x1b[13;2~",
            ),
            (
                KeyEvent::new(KeyCode::F(13), KeyMods::NONE),
                1,
                "\x1b[57376u",
            ),
            (a.with_kind(release), 3, "\x1b[97;1:3u"),
            (ctrl_a.with_kind(KeyEventKind::Repeat), 3, "\x1b[97;5:2u"),
            (
                KeyEvent::new(KeyCode::Up, KeyMods::NONE).with_kind(release),
                3,
                "\x1b[1;1:3A",
            ),
            (
                KeyEvent::new(KeyCode::Enter, KeyMods::NONE).with_kind(release),
                3,
                "",
            ),
            (a, 8, "\x1b[97u"),
            (KeyEvent::new(KeyCode::Enter, KeyMods::NONE), 8, "\x1b[13u"),
            (
                KeyEvent::new(KeyCode::Modifier(ModifierKey::LeftShift), KeyMods::SHIFT),
                8,
                "\x1b[57441;2u",
            ),
            (
                KeyEvent::new(KeyCode::Modifier(ModifierKey::LeftShift), KeyMods::SHIFT),
                1,
                "",
            ),
            (
                KeyEvent::new(KeyCode::CapsLock, KeyMods::NONE).with_locks(KeyLocks {
                    caps_lock: true,
                    num_lock: false,
                }),
                8,
                "\x1b[57358;65u",
            ),
            (shift_a, 12, "\x1b[97:65;2u"),
            (
                char_key(PhysicalKey::KeyA, 'ф', 'ф', KeyMods::NONE),
                12,
                "\x1b[1092::97u",
            ),
            (a, 24, "\x1b[97;;97u"),
            (shift_a, 24, "\x1b[97;2;65u"),
            (
                KeyEvent::new(KeyCode::Char('5'), KeyMods::NONE)
                    .with_physical(Some(PhysicalKey::Numpad5))
                    .with_unshifted(Some('5'))
                    .with_text(KeyText::from_char('5')),
                8,
                "\x1b[57404u",
            ),
            (
                KeyEvent::new(KeyCode::Left, KeyMods::NONE)
                    .with_physical(Some(PhysicalKey::Numpad4)),
                8,
                "\x1b[57417u",
            ),
        ] {
            assert_eq!(encode(key, kitty(bits)), expected, "{key:?} under {bits}");
        }
    }

    #[test]
    fn modify_other_keys_sends_what_the_legacy_encoding_loses() {
        let level = |level| TerminalKeyModes {
            modify_other_keys: level,
            ..TerminalKeyModes::default()
        };
        let ctrl = |ch| char_key(PhysicalKey::Digit1, ch, ch, KeyMods::CTRL);
        let ctrl_shift_a = char_key(
            PhysicalKey::KeyA,
            'A',
            'a',
            KeyMods {
                ctrl: true,
                shift: true,
                ..KeyMods::NONE
            },
        );
        for (key, mode, expected) in [
            (ctrl('1'), ModifyOtherKeys::Level1, "\x1b[27;5;49~"),
            (ctrl('a'), ModifyOtherKeys::Level1, "\x01"),
            (ctrl_shift_a, ModifyOtherKeys::Level1, "\x1b[27;6;65~"),
            (ctrl('a'), ModifyOtherKeys::Level2, "\x1b[27;5;97~"),
            (
                KeyEvent::new(KeyCode::Enter, KeyMods::CTRL),
                ModifyOtherKeys::Level1,
                "\x1b[27;5;13~",
            ),
            (ctrl('1'), ModifyOtherKeys::Off, ""),
        ] {
            assert_eq!(encode(key, level(mode)), expected, "{key:?} at {mode:?}");
        }
    }

    #[test]
    fn legacy_keys_send_what_the_layout_typed() {
        let legacy = TerminalKeyModes::default();
        // AltGr text, and text from a dead key or composed without a single character.
        let altgr = char_key(PhysicalKey::KeyA, 'ą', 'a', KeyMods::NONE);
        assert_eq!(encode(altgr, legacy), "ą");
        let composed = KeyEvent::new(KeyCode::Unidentified, KeyMods::NONE)
            .with_text(KeyText::new("e\u{301}").unwrap());
        assert_eq!(encode(composed, legacy), "e\u{301}");
        // Ctrl+C is SIGINT on a Russian layout too.
        let ctrl_c = char_key(PhysicalKey::KeyC, 'с', 'с', KeyMods::CTRL);
        assert_eq!(encode(ctrl_c, legacy), "\x03");
        assert_eq!(
            encode(KeyEvent::new(KeyCode::F(1), KeyMods::NONE), legacy),
            "\x1bOP"
        );
        // DECKPAM with Num Lock off.
        let keypad_enter = KeyEvent::new(KeyCode::Enter, KeyMods::NONE)
            .with_physical(Some(PhysicalKey::NumpadEnter));
        let keypad = TerminalKeyModes {
            app_keypad: true,
            ..legacy
        };
        assert_eq!(encode(keypad_enter, keypad), "\x1bOM");
        assert_eq!(encode(keypad_enter, legacy), "\r");
    }

    #[test]
    fn scanner_follows_modify_other_keys_across_reads_and_strings() {
        let mut scanner = ModifyOtherKeysScanner::default();
        scanner.scan(b"\x1b[>4;");
        scanner.scan(b"2m");
        assert_eq!(scanner.level(), ModifyOtherKeys::Level2);
        scanner.scan(b"\x1b]0;\x1b[>4;1m\x07");
        assert_eq!(scanner.level(), ModifyOtherKeys::Level2, "inside a title");
        scanner.scan(b"\x1b[>4;1m");
        assert_eq!(scanner.level(), ModifyOtherKeys::Level1);
        scanner.scan(b"\x1b[>4n");
        assert_eq!(scanner.level(), ModifyOtherKeys::Off);
        scanner.scan(b"\x1b[>4;2m\x1bc");
        assert_eq!(scanner.level(), ModifyOtherKeys::Off, "a hard reset");
    }
}
