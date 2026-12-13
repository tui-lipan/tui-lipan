use crate::app::input::convert;
use crate::core::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyLocks, KeyMods, MediaKey, ModifierKey,
};
use crate::host::HostEvent;

use std::sync::atomic::{AtomicU64, Ordering};

// The low bit enables associated text. A new generation also clears any held AltGr state.
static MODE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn set_all_keys(enabled: bool) {
    let previous = MODE.load(Ordering::Relaxed);
    MODE.store(
        ((previous >> 1) + 1) * 2 + u64::from(enabled),
        Ordering::Relaxed,
    );
}

#[derive(Default)]
pub(super) struct Keyboard {
    right_alt: bool,
    mode: u64,
}

pub(super) fn legacy(bytes: &[u8]) -> Option<HostEvent> {
    let (alt, bytes) = match bytes {
        [27, 27] | [27] => (false, &[27][..]),
        [27, rest @ ..] => (true, rest),
        _ => (false, bytes),
    };
    let mut mods = KeyMods {
        alt,
        ..Default::default()
    };
    let code = match bytes {
        [27] => KeyCode::Esc,
        [13] => KeyCode::Enter,
        [9] => KeyCode::Tab,
        [127] => KeyCode::Backspace,
        [c @ 0..=31] => {
            mods.ctrl = true;
            KeyCode::Char(match c {
                0 => ' ',
                1..=26 => char::from(b'a' + c - 1),
                _ => char::from(b'4' + c - 28),
            })
        }
        _ => {
            let ch = std::str::from_utf8(bytes).ok()?.chars().next()?;
            mods.shift = ch.is_uppercase();
            KeyCode::Char(ch)
        }
    };
    Some(key(code, mods, KeyEventKind::Press, 0, false))
}

fn key(code: KeyCode, mods: KeyMods, kind: KeyEventKind, mask: u16, keypad: bool) -> HostEvent {
    HostEvent::Key(
        KeyEvent::new(code, mods)
            .with_kind(kind)
            .with_physical(keypad.then(|| convert::keypad_key(code)).flatten())
            .with_text(convert::reported_text(code, kind, mods))
            .with_locks(KeyLocks {
                caps_lock: mask & 64 != 0,
                num_lock: mask & 128 != 0,
            }),
    )
}

impl Keyboard {
    pub(super) fn focus_lost(&mut self) {
        self.right_alt = false;
    }

    pub(super) fn sequence(&mut self, params: &str, final_byte: u8) -> Option<HostEvent> {
        if final_byte == b'u' {
            let mode = MODE.load(Ordering::Relaxed);
            if mode != self.mode {
                self.right_alt = false;
                self.mode = mode;
            }
        }
        self.decode(params, final_byte)
    }

    fn decode(&mut self, params: &str, final_byte: u8) -> Option<HostEvent> {
        let mut fields = params.split(';');
        let mut keys = fields.next()?.split(':');
        let first = keys.next()?;
        let modifiers = fields.next().unwrap_or(match final_byte {
            b'u' | b'~' => "1",
            _ => first,
        });
        let mut modifiers = modifiers.split(':');
        let mask = match modifiers.next()? {
            "" => 0,
            value => value.parse::<u16>().ok()?.saturating_sub(1),
        };
        let kind = match modifiers.next().unwrap_or("1") {
            "1" => KeyEventKind::Press,
            "2" => KeyEventKind::Repeat,
            "3" => KeyEventKind::Release,
            _ => return None,
        };
        let mut mods = KeyMods {
            shift: mask & 1 != 0,
            alt: mask & 2 != 0,
            ctrl: mask & 4 != 0,
            super_key: mask & 8 != 0,
            hyper: mask & 16 != 0,
            meta: mask & 32 != 0,
        };
        let mut keypad = false;
        let code = match final_byte {
            b'u' => {
                let point = first.parse().ok()?;
                if self.mode & 1 != 0 {
                    // In all-keys mode the third field is the text produced by the layout/IME.
                    // A right Alt that produces text consumes AltGr's synthetic Ctrl+Alt.
                    if matches!(point, 57449 | 57453) {
                        self.right_alt = kind != KeyEventKind::Release;
                    } else if !mods.alt {
                        self.right_alt = false;
                    }
                    let text = fields.next().unwrap_or("");
                    let printable = point == 0
                        || (point >= 32 && point != 127 && !(57344..=63743).contains(&point));
                    if printable
                        && mask & 56 == 0
                        && (mask & 6 == 0 || (self.right_alt && !text.is_empty()))
                    {
                        if kind == KeyEventKind::Release || text.is_empty() {
                            return None;
                        }
                        let mut chars = text
                            .split(':')
                            .map(|s| char::from_u32(s.parse().ok()?).filter(|ch| !ch.is_control()));
                        let first = chars.next()??;
                        if let Some(second) = chars.next() {
                            let mut text = String::from(first);
                            text.push(second?);
                            for ch in chars {
                                text.push(ch?);
                            }
                            return Some(HostEvent::Paste(text));
                        }
                        mods.alt = false;
                        mods.ctrl = false;
                        return Some(key(KeyCode::Char(first), mods, kind, mask, false));
                    }
                }
                keypad = (57399..=57427).contains(&point);
                let mut code = kitty_code(point)?;
                // Ghostty on Wayland can report LeftShift up as CapsLock up with Shift held.
                if code == KeyCode::CapsLock && kind == KeyEventKind::Release && mods.shift {
                    code = KeyCode::Modifier(ModifierKey::LeftShift);
                }
                if let KeyCode::Modifier(side) = code {
                    use ModifierKey::*;
                    match side {
                        LeftShift | RightShift => mods.shift = true,
                        LeftAlt | RightAlt => mods.alt = true,
                        LeftControl | RightControl => mods.ctrl = true,
                        LeftSuper | RightSuper => mods.super_key = true,
                        LeftHyper | RightHyper => mods.hyper = true,
                        LeftMeta | RightMeta => mods.meta = true,
                        AltGraph | IsoLevel5Shift => {}
                    }
                }
                if mods.shift
                    && matches!(code, KeyCode::Char(_))
                    && let Some(ch) = keys
                        .next()
                        .and_then(|s| s.parse().ok())
                        .and_then(char::from_u32)
                        .filter(|ch| !ch.is_control())
                {
                    code = KeyCode::Char(ch);
                    mods.shift = false;
                }
                if code == KeyCode::Tab && mods.shift {
                    KeyCode::BackTab
                } else {
                    code
                }
            }
            b'~' => match first.parse::<u8>().ok()? {
                1 | 7 => KeyCode::Home,
                2 => KeyCode::Insert,
                3 => KeyCode::Delete,
                4 | 8 => KeyCode::End,
                5 => KeyCode::PageUp,
                6 => KeyCode::PageDown,
                n @ 11..=15 => KeyCode::F(n - 10),
                n @ 17..=21 => KeyCode::F(n - 11),
                n @ 23..=26 => KeyCode::F(n - 12),
                n @ 28..=29 => KeyCode::F(n - 15),
                n @ 31..=34 => KeyCode::F(n - 17),
                27 => kitty_code(fields.next()?.parse().ok()?)?,
                _ => return None,
            },
            b'A' => KeyCode::Up,
            b'B' => KeyCode::Down,
            b'C' => KeyCode::Right,
            b'D' => KeyCode::Left,
            b'F' => KeyCode::End,
            b'H' => KeyCode::Home,
            b'P'..=b'T' => KeyCode::F(final_byte - b'P' + 1),
            b'Z' => {
                mods.shift = true;
                KeyCode::BackTab
            }
            _ => return None,
        };
        Some(key(code, mods, kind, mask, keypad))
    }
}

/// Kitty functional keys occupy consecutive ranges in the private use area.
fn kitty_code(point: u32) -> Option<KeyCode> {
    use KeyCode::*;
    const SPECIAL: [KeyCode; 20] = [
        Esc,
        Enter,
        Tab,
        Backspace,
        Insert,
        Delete,
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
        Home,
        End,
        CapsLock,
        ScrollLock,
        NumLock,
        PrintScreen,
        Pause,
        Menu,
    ];
    const PAD: [KeyCode; 19] = [
        Char('.'),
        Char('/'),
        Char('*'),
        Char('-'),
        Char('+'),
        Enter,
        Char('='),
        Char(','),
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
        Home,
        End,
        Insert,
        Delete,
        Unidentified,
    ];
    const MEDIA: [MediaKey; 13] = {
        use MediaKey::*;
        [
            Play,
            Pause,
            PlayPause,
            Reverse,
            Stop,
            FastForward,
            Rewind,
            TrackNext,
            TrackPrevious,
            Record,
            LowerVolume,
            RaiseVolume,
            MuteVolume,
        ]
    };
    const MODS: [ModifierKey; 14] = {
        use ModifierKey::*;
        [
            LeftShift,
            LeftControl,
            LeftAlt,
            LeftSuper,
            LeftHyper,
            LeftMeta,
            RightShift,
            RightControl,
            RightAlt,
            RightSuper,
            RightHyper,
            RightMeta,
            AltGraph,
            IsoLevel5Shift,
        ]
    };
    Some(match point {
        27 => Esc,
        13 => Enter,
        9 => Tab,
        127 => Backspace,
        57344..=57363 => SPECIAL[(point - 57344) as usize],
        57364..=57398 => F((point - 57363) as u8),
        57399..=57408 => Char(char::from(b'0' + (point - 57399) as u8)),
        57409..=57427 => PAD[(point - 57409) as usize],
        57428..=57440 => Media(MEDIA[(point - 57428) as usize]),
        57441..=57454 => Modifier(MODS[(point - 57441) as usize]),
        _ => Char(char::from_u32(point)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_text_altgr_and_shortcuts_remain_distinct() {
        let mut kb = Keyboard {
            mode: 1,
            ..Default::default()
        };
        let mut key = |s| match kb.decode(s, b'u') {
            Some(HostEvent::Key(k)) => Some((k.code, k.mods)),
            None => None,
            _ => panic!("expected a key"),
        };
        assert_eq!(key("97;2;65"), Some((KeyCode::Char('A'), KeyMods::SHIFT)));
        assert_eq!(key("97;2:3"), None);
        assert_eq!(key("39;1"), None);
        assert_eq!(key("101;1;233"), Some((KeyCode::Char('é'), KeyMods::NONE)));
        assert_eq!(key("106;3"), Some((KeyCode::Char('j'), KeyMods::ALT)));
        key("57449;3");
        assert_eq!(key("108;7;322"), Some((KeyCode::Char('ł'), KeyMods::NONE)));
        assert_eq!(key("108;4;321"), Some((KeyCode::Char('Ł'), KeyMods::SHIFT)));
        assert_eq!(key("106;3"), Some((KeyCode::Char('j'), KeyMods::ALT)));
        kb.focus_lost();
        assert!(
            matches!(kb.decode("108;3;322",b'u'),Some(HostEvent::Key(k)) if k.mods.alt && k.code==KeyCode::Char('l'))
        );
        assert_eq!(
            kb.decode("0;1;20320:22909", b'u'),
            Some(HostEvent::Paste("你好".into()))
        );
    }
}
