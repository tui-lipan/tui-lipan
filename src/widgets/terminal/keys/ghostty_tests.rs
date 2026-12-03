//! Our encoder against Ghostty's, from libghostty-vt, for the same keys, layouts and modes.
// The comparison calls libghostty-vt through its C API.
#![allow(unsafe_code)]

use std::fmt::Write as _;
use std::ptr;

use ghostty_vt_sys as sys;

use super::{KittyKeyboardFlags, ModifyOtherKeys, TerminalKeyModes, key_event_to_bytes};
use crate::core::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyLocks, KeyMods, KeyText, ModifierKey, ModifierSide,
    ModifierSides, PhysicalKey,
};

/// A key as a layout produces it: where it is, what it means, what it types with and without
/// Shift.
#[derive(Clone, Copy)]
struct Stroke {
    physical: PhysicalKey,
    code: KeyCode,
    unshifted: Option<char>,
    text: Option<&'static str>,
}

const fn stroke(
    physical: PhysicalKey,
    code: KeyCode,
    unshifted: Option<char>,
    text: Option<&'static str>,
) -> Stroke {
    Stroke {
        physical,
        code,
        unshifted,
        text,
    }
}

fn ghostty_key(physical: PhysicalKey) -> sys::GhosttyKey {
    use PhysicalKey as P;
    match physical {
        P::KeyA => sys::GHOSTTY_KEY_A,
        P::KeyQ => sys::GHOSTTY_KEY_Q,
        P::KeyE => sys::GHOSTTY_KEY_E,
        P::Digit1 => sys::GHOSTTY_KEY_DIGIT_1,
        P::Digit2 => sys::GHOSTTY_KEY_DIGIT_2,
        P::Semicolon => sys::GHOSTTY_KEY_SEMICOLON,
        P::BracketLeft => sys::GHOSTTY_KEY_BRACKET_LEFT,
        P::Slash => sys::GHOSTTY_KEY_SLASH,
        P::Space => sys::GHOSTTY_KEY_SPACE,
        P::Enter => sys::GHOSTTY_KEY_ENTER,
        P::Tab => sys::GHOSTTY_KEY_TAB,
        P::Backspace => sys::GHOSTTY_KEY_BACKSPACE,
        P::Escape => sys::GHOSTTY_KEY_ESCAPE,
        P::ArrowUp => sys::GHOSTTY_KEY_ARROW_UP,
        P::ArrowLeft => sys::GHOSTTY_KEY_ARROW_LEFT,
        P::Home => sys::GHOSTTY_KEY_HOME,
        P::End => sys::GHOSTTY_KEY_END,
        P::PageUp => sys::GHOSTTY_KEY_PAGE_UP,
        P::Insert => sys::GHOSTTY_KEY_INSERT,
        P::Delete => sys::GHOSTTY_KEY_DELETE,
        P::F(1) => sys::GHOSTTY_KEY_F1,
        P::F(3) => sys::GHOSTTY_KEY_F3,
        P::F(5) => sys::GHOSTTY_KEY_F5,
        P::F(12) => sys::GHOSTTY_KEY_F12,
        P::F(13) => sys::GHOSTTY_KEY_F13,
        P::Numpad5 => sys::GHOSTTY_KEY_NUMPAD_5,
        P::NumpadAdd => sys::GHOSTTY_KEY_NUMPAD_ADD,
        P::NumpadEnter => sys::GHOSTTY_KEY_NUMPAD_ENTER,
        P::CapsLock => sys::GHOSTTY_KEY_CAPS_LOCK,
        P::ShiftLeft => sys::GHOSTTY_KEY_SHIFT_LEFT,
        P::AltRight => sys::GHOSTTY_KEY_ALT_RIGHT,
        P::ScrollLock => sys::GHOSTTY_KEY_SCROLL_LOCK,
        P::PrintScreen => sys::GHOSTTY_KEY_PRINT_SCREEN,
        other => panic!("no Ghostty key for {other:?} in this table"),
    }
}

/// US keys, then keys of other layouts: Polish AltGr, a German dead key, Russian, and French
/// AZERTY's digit row.
fn strokes() -> Vec<(&'static str, Stroke, bool)> {
    use KeyCode as C;
    use PhysicalKey as P;
    let mut strokes = vec![
        (
            "a",
            stroke(P::KeyA, C::Char('a'), Some('a'), Some("a")),
            true,
        ),
        (
            "1",
            stroke(P::Digit1, C::Char('1'), Some('1'), Some("1")),
            true,
        ),
        (
            "2",
            stroke(P::Digit2, C::Char('2'), Some('2'), Some("2")),
            true,
        ),
        (
            ";",
            stroke(P::Semicolon, C::Char(';'), Some(';'), Some(";")),
            true,
        ),
        (
            "[",
            stroke(P::BracketLeft, C::Char('['), Some('['), Some("[")),
            true,
        ),
        (
            "/",
            stroke(P::Slash, C::Char('/'), Some('/'), Some("/")),
            true,
        ),
        (
            "space",
            stroke(P::Space, C::Char(' '), Some(' '), Some(" ")),
            true,
        ),
        ("enter", stroke(P::Enter, C::Enter, None, None), false),
        ("tab", stroke(P::Tab, C::Tab, None, None), false),
        (
            "backspace",
            stroke(P::Backspace, C::Backspace, None, None),
            false,
        ),
        ("esc", stroke(P::Escape, C::Esc, None, None), false),
        ("up", stroke(P::ArrowUp, C::Up, None, None), false),
        ("left", stroke(P::ArrowLeft, C::Left, None, None), false),
        ("home", stroke(P::Home, C::Home, None, None), false),
        ("end", stroke(P::End, C::End, None, None), false),
        ("pageup", stroke(P::PageUp, C::PageUp, None, None), false),
        ("insert", stroke(P::Insert, C::Insert, None, None), false),
        ("delete", stroke(P::Delete, C::Delete, None, None), false),
        ("f1", stroke(P::F(1), C::F(1), None, None), false),
        ("f3", stroke(P::F(3), C::F(3), None, None), false),
        ("f5", stroke(P::F(5), C::F(5), None, None), false),
        ("f12", stroke(P::F(12), C::F(12), None, None), false),
        ("f13", stroke(P::F(13), C::F(13), None, None), false),
        (
            "kp5",
            stroke(P::Numpad5, C::Char('5'), Some('5'), Some("5")),
            true,
        ),
        (
            "kp+",
            stroke(P::NumpadAdd, C::Char('+'), Some('+'), Some("+")),
            true,
        ),
        (
            "kpenter",
            stroke(P::NumpadEnter, C::Enter, None, None),
            false,
        ),
        (
            "capslock",
            stroke(P::CapsLock, C::CapsLock, None, None),
            false,
        ),
        (
            "scrolllock",
            stroke(P::ScrollLock, C::ScrollLock, None, None),
            false,
        ),
        (
            "printscreen",
            stroke(P::PrintScreen, C::PrintScreen, None, None),
            false,
        ),
        (
            "lshift",
            stroke(
                P::ShiftLeft,
                C::Modifier(ModifierKey::LeftShift),
                None,
                None,
            ),
            false,
        ),
        // Polish (programmer): AltGr+a, which no modifier reports.
        (
            "pl ą",
            stroke(P::KeyA, C::Char('ą'), Some('a'), Some("ą")),
            false,
        ),
        // German: a dead acute, then e.
        (
            "de é",
            stroke(P::KeyE, C::Char('é'), Some('e'), Some("é")),
            false,
        ),
        // Russian: the key a US layout has as `a`.
        (
            "ru ф",
            stroke(P::KeyA, C::Char('ф'), Some('ф'), Some("ф")),
            true,
        ),
        // French AZERTY: the 1 key types & and, with Shift, 1.
        (
            "fr &",
            stroke(P::Digit1, C::Char('&'), Some('&'), Some("&")),
            true,
        ),
    ];
    // Text a key typed that is no one character: e with a combining acute.
    strokes.push((
        "e+◌́",
        stroke(P::KeyE, C::Unidentified, None, Some("e\u{301}")),
        false,
    ));
    strokes
}

/// What a key with Shift held types on these layouts.
fn shifted(stroke: Stroke) -> (KeyCode, Option<&'static str>) {
    match stroke.code {
        KeyCode::Char('a') => (KeyCode::Char('A'), Some("A")),
        KeyCode::Char('1') => (KeyCode::Char('!'), Some("!")),
        KeyCode::Char('2') => (KeyCode::Char('@'), Some("@")),
        KeyCode::Char(';') => (KeyCode::Char(':'), Some(":")),
        KeyCode::Char('[') => (KeyCode::Char('{'), Some("{")),
        KeyCode::Char('/') => (KeyCode::Char('?'), Some("?")),
        KeyCode::Char('ф') => (KeyCode::Char('Ф'), Some("Ф")),
        KeyCode::Char('&') => (KeyCode::Char('1'), Some("1")),
        KeyCode::Tab => (KeyCode::BackTab, None),
        code => (code, stroke.text),
    }
}

const MOD_SETS: [(&str, KeyMods); 8] = [
    ("", KeyMods::NONE),
    ("S-", KeyMods::SHIFT),
    ("C-", KeyMods::CTRL),
    ("A-", KeyMods::ALT),
    (
        "CS-",
        KeyMods {
            ctrl: true,
            shift: true,
            ..KeyMods::NONE
        },
    ),
    (
        "CA-",
        KeyMods {
            ctrl: true,
            alt: true,
            ..KeyMods::NONE
        },
    ),
    (
        "AS-",
        KeyMods {
            alt: true,
            shift: true,
            ..KeyMods::NONE
        },
    ),
    ("W-", KeyMods::SUPER),
];

/// Our key event and Ghostty's inputs for a stroke with `mods`, as a window reports it.
fn event(stroke: Stroke, mods: KeyMods, kind: KeyEventKind, locks: KeyLocks) -> KeyEvent {
    let (code, text) = if mods.shift {
        shifted(stroke)
    } else {
        (stroke.code, stroke.text)
    };
    let shortcut = mods.ctrl || mods.alt || mods.super_key;
    let text = text
        .filter(|_| !shortcut && kind != KeyEventKind::Release)
        .map_or(KeyText::EMPTY, |text| KeyText::new(text).unwrap());
    KeyEvent::new(code, mods)
        .with_kind(kind)
        .with_physical(Some(stroke.physical))
        .with_unshifted(stroke.unshifted)
        .with_text(text)
        .with_sides(ModifierSides {
            shift: if mods.shift {
                ModifierSide::Left
            } else {
                ModifierSide::Unknown
            },
            ..ModifierSides::UNKNOWN
        })
        .with_locks(locks)
}

struct Ghostty {
    encoder: sys::GhosttyKeyEncoder,
    event: sys::GhosttyKeyEvent,
}

impl Ghostty {
    fn new() -> Self {
        let mut encoder = ptr::null_mut();
        let mut event = ptr::null_mut();
        unsafe {
            assert_eq!(
                sys::ghostty_key_encoder_new(ptr::null(), &raw mut encoder),
                sys::GHOSTTY_SUCCESS
            );
            assert_eq!(
                sys::ghostty_key_event_new(ptr::null(), &raw mut event),
                sys::GHOSTTY_SUCCESS
            );
        }
        Self { encoder, event }
    }

    fn set_modes(&mut self, modes: TerminalKeyModes) {
        let set_bool = |option, value: bool| unsafe {
            sys::ghostty_key_encoder_set(self.encoder, option, (&raw const value).cast());
        };
        set_bool(
            sys::GHOSTTY_KEY_ENCODER_OPT_CURSOR_KEY_APPLICATION,
            modes.app_cursor,
        );
        set_bool(
            sys::GHOSTTY_KEY_ENCODER_OPT_KEYPAD_KEY_APPLICATION,
            modes.app_keypad,
        );
        set_bool(
            sys::GHOSTTY_KEY_ENCODER_OPT_MODIFY_OTHER_KEYS_STATE_2,
            modes.modify_other_keys == ModifyOtherKeys::Level2,
        );
        set_bool(sys::GHOSTTY_KEY_ENCODER_OPT_ALT_ESC_PREFIX, true);
        #[cfg(target_vendor = "apple")]
        {
            // The matrix supplies logical Alt. Ghostty otherwise treats Option as text input.
            let option_as_alt = sys::GHOSTTY_OPTION_AS_ALT_TRUE;
            unsafe {
                sys::ghostty_key_encoder_set(
                    self.encoder,
                    sys::GHOSTTY_KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT,
                    (&raw const option_as_alt).cast(),
                );
            }
        }
        let flags = modes.kitty_keyboard.bits();
        unsafe {
            sys::ghostty_key_encoder_set(
                self.encoder,
                sys::GHOSTTY_KEY_ENCODER_OPT_KITTY_FLAGS,
                (&raw const flags).cast(),
            );
        }
    }

    fn encode(&mut self, key: &KeyEvent, stroke: Stroke) -> Vec<u8> {
        let mut mods = 0u32;
        for (held, bit) in [
            (key.mods.shift, sys::GHOSTTY_MODS_SHIFT),
            (key.mods.ctrl, sys::GHOSTTY_MODS_CTRL),
            (key.mods.alt, sys::GHOSTTY_MODS_ALT),
            (key.mods.super_key, sys::GHOSTTY_MODS_SUPER),
            (key.locks.caps_lock, sys::GHOSTTY_MODS_CAPS_LOCK),
            (key.locks.num_lock, sys::GHOSTTY_MODS_NUM_LOCK),
        ] {
            if held {
                mods |= bit;
            }
        }
        // Ghostty is told the text a key types without Ctrl and Alt, as its own windows tell it.
        let (_, shifted_text) = if key.mods.shift {
            shifted(stroke)
        } else {
            (stroke.code, stroke.text)
        };
        let utf8 = if key.kind == KeyEventKind::Release {
            ""
        } else {
            shifted_text.unwrap_or_default()
        };
        let consumed = if key.mods.shift
            && key
                .unshifted
                .is_some_and(|unshifted| !utf8.starts_with(unshifted))
            && !utf8.is_empty()
        {
            sys::GHOSTTY_MODS_SHIFT
        } else {
            0
        };
        let action = match key.kind {
            KeyEventKind::Press => sys::GHOSTTY_KEY_ACTION_PRESS,
            KeyEventKind::Repeat => sys::GHOSTTY_KEY_ACTION_REPEAT,
            KeyEventKind::Release => sys::GHOSTTY_KEY_ACTION_RELEASE,
        };
        let mut buf = [0u8; 128];
        let mut written = 0usize;
        unsafe {
            sys::ghostty_key_event_set_action(self.event, action);
            sys::ghostty_key_event_set_key(self.event, ghostty_key(stroke.physical));
            sys::ghostty_key_event_set_mods(self.event, mods as sys::GhosttyMods);
            sys::ghostty_key_event_set_consumed_mods(self.event, consumed as sys::GhosttyMods);
            sys::ghostty_key_event_set_utf8(
                self.event,
                sys::GhosttyString {
                    ptr: utf8.as_ptr(),
                    len: utf8.len(),
                },
            );
            sys::ghostty_key_event_set_unshifted_codepoint(
                self.event,
                stroke.unshifted.map_or(0, |ch| ch as u32),
            );
            assert_eq!(
                sys::ghostty_key_encoder_encode(
                    self.encoder,
                    self.event,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut written,
                ),
                sys::GHOSTTY_SUCCESS
            );
        }
        buf[..written].to_vec()
    }
}

impl Drop for Ghostty {
    fn drop(&mut self) {
        unsafe {
            sys::ghostty_key_event_free(self.event);
            sys::ghostty_key_encoder_free(self.encoder);
        }
    }
}

fn modes() -> Vec<(String, TerminalKeyModes)> {
    let mut modes = vec![
        ("legacy".to_string(), TerminalKeyModes::default()),
        (
            "decckm".to_string(),
            TerminalKeyModes {
                app_cursor: true,
                ..TerminalKeyModes::default()
            },
        ),
        (
            "mok2".to_string(),
            TerminalKeyModes {
                modify_other_keys: ModifyOtherKeys::Level2,
                ..TerminalKeyModes::default()
            },
        ),
    ];
    for bits in [1, 2, 3, 5, 8, 9, 11, 15, 17, 25, 31] {
        modes.push((
            format!("kitty{bits}"),
            TerminalKeyModes {
                kitty_keyboard: KittyKeyboardFlags::from_bits(bits),
                ..TerminalKeyModes::default()
            },
        ));
    }
    modes
}

fn show(bytes: &[u8]) -> String {
    bytes.escape_ascii().to_string()
}

/// Where we mean to differ from Ghostty, and why.
fn deliberate(mode: &str, mods: KeyMods, key: &KeyEvent, ours: &[u8], theirs: &[u8]) -> bool {
    let legacy = matches!(mode, "legacy" | "decckm" | "mok2");
    // Super has no legacy encoding: we leave the chord to the app instead of typing the key.
    (legacy && mods.super_key && ours.is_empty())
        // Ctrl+Backspace sends readline's backward-kill-word, as Alt+Backspace does, and under
        // modifyOtherKeys the sequence it asked for; Ghostty sends Ctrl+H.
        || (legacy
            && key.code == KeyCode::Backspace
            && mods.ctrl
            && (ours == b"\x1b\x7f" || ours == b"\x1b[27;5;127~"))
        // A Ctrl chord no control code has bubbles to the app; Ghostty types the key, or sends
        // fixterms' CSI u, which a legacy program cannot read.
        || (legacy && mods.ctrl && ours.is_empty())
        // Ctrl+Shift+A is Ctrl+A, and Ctrl+[ is Esc, as xterm sends them; Ghostty sends CSI u.
        || (legacy
            && mods.ctrl
            && ours.len() <= 2
            && ours.last().is_some_and(|&byte| byte < 0x20)
            && theirs.ends_with(b"u"))
        // Modified Enter, Tab and Esc keep their legacy bytes, which every program reads. Ghostty
        // sends `CSI 27 ; <mod> ; <code> ~` for them, as modifyOtherKeys does.
        || (matches!(mode, "legacy" | "decckm")
            && matches!(key.code, KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Esc)
            && theirs.starts_with(b"\x1b[27;"))
        // Shift+Insert and Shift+Page Up stay what the program knows, so it pastes and pages.
        || (legacy
            && mods == KeyMods::SHIFT
            && matches!(key.code, KeyCode::Insert | KeyCode::PageUp))
        // Kitty omits a press's event type; Ghostty writes `:1` after a letter key.
        || press_type_spelled_out(ours, theirs)
        // A release reports the alternate keys a press does, as Kitty does; Ghostty takes them from
        // the text typed, and a release types none.
        || (key.kind == KeyEventKind::Release
            && without_alternates(ours) == without_alternates(theirs))
        // Text no key names, typed with Ctrl, Alt or Super: a window reports no text for a
        // shortcut, and there is no key to report instead.
        || (key.code == KeyCode::Unidentified && ours.is_empty() && !mods.is_empty() && mods != KeyMods::SHIFT)
        // On macOS, Ghostty's `legacyAltPrefix` treats multi-byte UTF-8 under Alt as an AppKit
        // Option translation and substitutes `unshifted_codepoint`; our encoder is platform-neutral
        // and prefixes the logical character, matching Ghostty on Linux and Windows.
        || macos_alt_unshifted(mode, mods, key, theirs)
}

#[cfg(target_os = "macos")]
fn macos_alt_unshifted(mode: &str, mods: KeyMods, key: &KeyEvent, theirs: &[u8]) -> bool {
    if !matches!(mode, "legacy" | "decckm") || !mods.alt || mods.ctrl || mods.super_key {
        return false;
    }
    let Some(unshifted) = key.unshifted else {
        return false;
    };
    let KeyCode::Char(ch) = key.code else {
        return false;
    };
    if ch.len_utf8() <= 1 || ch == unshifted {
        return false;
    }
    let mut expected = vec![0x1b];
    let mut buf = [0u8; 4];
    expected.extend_from_slice(unshifted.encode_utf8(&mut buf).as_bytes());
    theirs == expected
}

#[cfg(not(target_os = "macos"))]
fn macos_alt_unshifted(_mode: &str, _mods: KeyMods, _key: &KeyEvent, _theirs: &[u8]) -> bool {
    false
}

/// `seq` without the alternate keys after its code, as in `CSI 97:65;2:3u`.
fn without_alternates(seq: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(seq);
    let Some((head, rest)) = text.split_once(';') else {
        return seq.to_vec();
    };
    let code = head.split(':').next().unwrap_or(head);
    format!("{code};{rest}").into_bytes()
}

/// Whether `theirs` is `ours` with a press's event type, `:1`, before a final letter.
fn press_type_spelled_out(ours: &[u8], theirs: &[u8]) -> bool {
    let Some((&last, head)) = ours.split_last() else {
        return false;
    };
    if !last.is_ascii_uppercase() {
        return false;
    }
    let mut spelled = if head == b"\x1b[" {
        b"\x1b[1;1".to_vec()
    } else {
        head.to_vec()
    };
    spelled.extend_from_slice(b":1");
    spelled.push(last);
    spelled == theirs
}

#[test]
fn keys_encode_as_ghostty_encodes_them() {
    let mut ghostty = Ghostty::new();
    let mut differences = String::new();
    let mut compared = 0;
    for (mode_name, modes) in modes() {
        ghostty.set_modes(modes);
        for (name, stroke, _) in strokes() {
            for (prefix, mods) in MOD_SETS {
                for kind in [
                    KeyEventKind::Press,
                    KeyEventKind::Repeat,
                    KeyEventKind::Release,
                ] {
                    for locks in [
                        KeyLocks::default(),
                        KeyLocks {
                            caps_lock: false,
                            num_lock: true,
                        },
                    ] {
                        let key = event(stroke, mods, kind, locks);
                        let ours = key_event_to_bytes(key, modes).unwrap_or_default();
                        let theirs = ghostty.encode(&key, stroke);
                        compared += 1;
                        if ours != theirs && !deliberate(&mode_name, mods, &key, &ours, &theirs) {
                            let _ = writeln!(
                                differences,
                                "{mode_name:8} {prefix}{name} {kind:?}{} ours={:?} ghostty={:?}",
                                if locks.num_lock { " +num" } else { "" },
                                show(&ours),
                                show(&theirs),
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(compared > 10_000, "{compared}");
    assert!(
        differences.is_empty(),
        "differences from Ghostty:\n{differences}"
    );
}
