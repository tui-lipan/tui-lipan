//! One chord step. Parsing and recording both produce this same identity.

use super::{KeyEventExpansionError, normalize_ctrl_char, shifted_us_layout_glyph};
use crate::core::event::{KeyCode, KeyEvent, KeyMods};

/// A step can specify up to three simultaneous keys. An event always has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct KeyStep {
    mods: KeyMods,
    codes: [Option<KeyCode>; 3],
}

impl KeyStep {
    pub(super) fn parse(raw: &str) -> Option<Self> {
        let lower = raw.to_ascii_lowercase();
        let mut rest = lower.as_str();
        let mut mods = KeyMods::NONE;
        while let Some((name, tail)) = rest.split_once(['-', '+']) {
            match name {
                "ctrl" | "control" => mods.ctrl = true,
                "alt" | "option" => mods.alt = true,
                "shift" => mods.shift = true,
                "cmd" | "super" | "command" | "meta" | "win" | "windows" => mods.super_key = true,
                "hyper" => mods.hyper = true,
                // The long-standing "meta" alias means Super.
                "metakey" => mods.meta = true,
                _ => break,
            }
            rest = tail;
        }

        let mut codes = [None; 3];
        let mut count = 0;
        loop {
            let (name, tail) = split_key(rest);
            let (code, tail) = match name {
                "page" | "back" => {
                    let (suffix, tail) = split_key(tail?);
                    let code = match (name, suffix) {
                        ("page", "up") => KeyCode::PageUp,
                        ("page", "down") => KeyCode::PageDown,
                        ("back", "tab") => KeyCode::BackTab,
                        _ => return None,
                    };
                    (code, tail)
                }
                _ => (parse_code(name)?, tail),
            };
            *codes.get_mut(count)? = Some(normalize_code(code, &mut mods));
            count += 1;
            let Some(tail) = tail else { break };
            rest = tail;
        }
        // A combination is unordered, unlike the steps of a chord.
        if count > 1 {
            codes[..count].sort_unstable_by_key(|code| code.map(code_order));
        }
        Some(Self { mods, codes })
    }

    pub(crate) fn from_event(mut key: KeyEvent) -> Self {
        if key.mods.shift
            && let KeyCode::Char(_) = key.code
            && let Some(base) = key.unshifted
        {
            key.code = KeyCode::Char(base);
        }
        let KeyEvent { code, mut mods, .. } = normalize_ctrl_char(key);
        let code = normalize_code(code, &mut mods);
        Self {
            mods,
            codes: [Some(code), None, None],
        }
    }

    pub(super) fn key_event(&self) -> Result<KeyEvent, KeyEventExpansionError> {
        let [Some(code), None, None] = self.codes else {
            return Err(KeyEventExpansionError::MultiKeyCombination);
        };
        let mut mods = self.mods;
        if !code.is_dispatched() {
            return Err(KeyEventExpansionError::UnsupportedKeyCode(key_name(code)));
        }
        if mods.shift {
            match code {
                KeyCode::Tab => {
                    mods.shift = false;
                    return Ok(KeyEvent::new(KeyCode::BackTab, mods));
                }
                KeyCode::Char(base) if let Some(shifted) = shifted_us_layout_glyph(base) => {
                    return Ok(
                        KeyEvent::new(KeyCode::Char(shifted), mods).with_unshifted(Some(base))
                    );
                }
                _ => {}
            }
        }
        Ok(KeyEvent::new(code, mods))
    }

    pub(super) fn canonical(&self) -> String {
        // Parsing "Meta" selects Super, so keep the distinct Meta key unambiguous.
        self.keycap(
            self.mods
                .label_with(crate::core::key::ModifierNames::Standard, "MetaKey"),
        )
    }

    fn keycap(&self, mut out: String) -> String {
        if !out.is_empty() {
            out.push('+');
        }
        for (i, &code) in self.codes.iter().flatten().enumerate() {
            if i != 0 {
                out.push('-');
            }
            out.push_str(&key_name(code));
        }
        out
    }

    pub(super) fn label(&self) -> String {
        if let [Some(KeyCode::Char(c)), None, None] = self.codes
            && c != ' '
        {
            if self.mods.is_empty() {
                return c.to_string();
            }
            if self.mods == KeyMods::SHIFT
                && let Some(shifted) = shifted_us_layout_glyph(c)
            {
                return shifted.to_string();
            }
        }
        self.keycap(self.mods.label())
    }

    pub(super) fn source(&self) -> String {
        let mods = self.mods;
        let mut out = String::new();
        for (held, name) in [
            (mods.ctrl, "ctrl"),
            (mods.alt, "alt"),
            (mods.super_key, "super"),
            (mods.hyper, "hyper"),
            (mods.meta, "metakey"),
            (mods.shift, "shift"),
        ] {
            if held {
                out.push_str(name);
                out.push('-');
            }
        }
        for (i, &code) in self.codes.iter().flatten().enumerate() {
            if i != 0 {
                out.push('-');
            }
            out.push_str(&source_name(code));
        }
        out
    }
}

fn normalize_code(code: KeyCode, mods: &mut KeyMods) -> KeyCode {
    match code {
        KeyCode::BackTab => {
            mods.shift = true;
            KeyCode::Tab
        }
        KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
        _ => code,
    }
}

const NAMED_KEYS: &[(&str, KeyCode)] = &[
    ("Backspace", KeyCode::Backspace),
    ("Enter", KeyCode::Enter),
    ("Left", KeyCode::Left),
    ("Right", KeyCode::Right),
    ("Up", KeyCode::Up),
    ("Down", KeyCode::Down),
    ("Home", KeyCode::Home),
    ("End", KeyCode::End),
    ("PageUp", KeyCode::PageUp),
    ("PageDown", KeyCode::PageDown),
    ("Tab", KeyCode::Tab),
    ("BackTab", KeyCode::BackTab),
    ("Delete", KeyCode::Delete),
    ("Insert", KeyCode::Insert),
    ("Esc", KeyCode::Esc),
    ("Space", KeyCode::Char(' ')),
];

// Preserve the established ordering for mixed simultaneous keys independently of display names.
fn code_order(code: KeyCode) -> (u8, u32) {
    match code {
        KeyCode::F(n) => (1, u32::from(n)),
        KeyCode::Char(c) => (2, u32::from(c)),
        KeyCode::Esc => (3, 0),
        _ => (
            0,
            NAMED_KEYS
                .iter()
                .position(|(_, key)| *key == code)
                .unwrap_or_default() as u32,
        ),
    }
}

// A final separator is itself a key, as in `ctrl--` or `ctrl++`.
fn split_key(raw: &str) -> (&str, Option<&str>) {
    match raw.split_once(['-', '+']) {
        Some((name, tail)) if raw.len() > 1 => (name, Some(tail)),
        _ => (raw, None),
    }
}

fn parse_code(raw: &str) -> Option<KeyCode> {
    let c = raw.chars().next()?;
    if c.len_utf8() == raw.len() {
        return (!c.is_control()).then_some(KeyCode::Char(c));
    }
    Some(match raw {
        "hyphen" | "minus" => KeyCode::Char('-'),
        "plus" => KeyCode::Char('+'),
        "comma" => KeyCode::Char(','),
        "semicolon" => KeyCode::Char(';'),
        "escape" => KeyCode::Esc,
        "return" => KeyCode::Enter,
        "del" => KeyCode::Delete,
        "ins" => KeyCode::Insert,
        _ if let Some(number) = raw.strip_prefix('f') => {
            let n = number.parse().ok()?;
            if number.starts_with(['0', '+']) || !(1..=35).contains(&n) {
                return None;
            }
            KeyCode::F(n)
        }
        _ => {
            NAMED_KEYS
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(raw))?
                .1
        }
    })
}

fn key_name(code: KeyCode) -> String {
    match code {
        KeyCode::Char(c) if c != ' ' => c.to_ascii_uppercase().to_string(),
        KeyCode::F(n) => format!("F{n}"),
        _ => NAMED_KEYS.iter().find(|(_, key)| *key == code).map_or_else(
            || KeyEvent::new(code, KeyMods::NONE).to_string(),
            |(name, _)| name.to_string(),
        ),
    }
}

fn source_name(code: KeyCode) -> String {
    match code {
        KeyCode::Char('-') => "minus".into(),
        KeyCode::Char('+') => "plus".into(),
        KeyCode::Char(',') => "comma".into(),
        _ => key_name(code).to_ascii_lowercase(),
    }
}
