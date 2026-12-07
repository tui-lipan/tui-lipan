//! Public keybinding parsing, matching, and formatting utilities.

use crate::core::event::{KeyCode, KeyEvent, KeyMods};
#[cfg(not(target_arch = "wasm32"))]
use crokey::{KeyCombination, crossterm};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
type KeyStep = KeyCombination;
#[cfg(target_arch = "wasm32")]
type KeyStep = Arc<str>;

/// One parsed keyboard shortcut, possibly a multi-key chord (e.g. "ctrl+x b").
#[derive(Clone, Debug)]
pub struct KeyBinding {
    steps: Vec<KeyStep>,
    canonical: Arc<str>,
}

impl PartialEq for KeyBinding {
    fn eq(&self, other: &Self) -> bool {
        self.steps == other.steps
    }
}

impl Eq for KeyBinding {}

impl Hash for KeyBinding {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.steps.hash(state);
    }
}

/// A set of alternative keybindings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct KeyBindings {
    bindings: Vec<KeyBinding>,
}

/// Parse error for keybinding strings.
#[derive(Clone, Debug, thiserror::Error)]
pub enum KeyBindingParseError {
    /// Invalid keybinding expression.
    #[error("invalid key binding: {0}")]
    Invalid(String),
}

/// Error returned by [`KeyBinding::key_events`].
///
/// Distinct from [`KeyBindingParseError`]: the binding already parsed, it just
/// cannot be expressed as one discrete [`KeyEvent`] per chord step.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyEventExpansionError {
    /// The step presses several key codes at once (e.g. a `crokey` multi-code combination).
    #[error("multi-key combinations cannot be expanded into a single key event")]
    MultiKeyCombination,
    /// The step uses a key code with no [`KeyCode`] equivalent.
    #[error("unsupported key code for event expansion: {0}")]
    UnsupportedKeyCode(String),
}

impl KeyBinding {
    /// Returns true when this binding matches the given sequence of key events.
    pub fn matches_sequence(&self, events: &[KeyEvent]) -> bool {
        self.steps.len() == events.len()
            && self.steps.iter().zip(events).all(|(step, event)| {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    *step == key_combination_from_event(*event)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    step.as_ref() == key_combination_from_event(event).as_ref()
                }
            })
    }

    /// Returns true if this is a chord (multi-step) binding.
    pub fn is_chord(&self) -> bool {
        self.steps.len() > 1
    }

    /// Returns the number of key steps in this binding.
    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    /// Expand this binding into one [`KeyEvent`] per chord step.
    ///
    /// For shifted printable keys, synthesize the character from a US layout and carry the
    /// unshifted key alongside it so the event can still match the binding.
    ///
    /// Combinations that press multiple key codes at once are rejected — send-keys and similar
    /// callers need a single discrete event per step.
    pub fn key_events(&self) -> Result<Vec<KeyEvent>, KeyEventExpansionError> {
        self.steps
            .iter()
            .map(|step| {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    key_event_from_combination(*step)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    key_event_from_canonical(step.as_ref())
                }
            })
            .collect()
    }

    /// Returns true when one binding would fire before the other could finish: the two are equal,
    /// or one's steps are a prefix of the other's (`ctrl+x` and `ctrl+x b`).
    ///
    /// Two such bindings cannot both be reachable in one keymap, so this is the check to run
    /// before assigning a binding to a second command.
    pub fn conflicts_with(&self, other: &KeyBinding) -> bool {
        let shared = self.steps.len().min(other.steps.len());
        self.steps[..shared] == other.steps[..shared]
    }

    /// Returns the canonical identity string for this binding (`Ctrl+Super+P`, `Ctrl+X B`).
    ///
    /// Equal bindings share one canonical string regardless of how they were written. For text
    /// shown to people use [`Self::label`]; for text written back to a config file use
    /// [`Self::to_source`].
    pub fn canonical(&self) -> &str {
        &self.canonical
    }

    /// Returns the canonical identity string in lowercase.
    pub fn canonical_lowercase(&self) -> String {
        self.canonical.to_ascii_lowercase()
    }

    /// Returns the binding in keycap notation for display.
    ///
    /// - A printable key with Ctrl, Alt, or Super is a keycap chord: every modifier is written
    ///   out, letters are uppercase, and case carries no meaning (`Ctrl+A`, `Ctrl+Shift+A`,
    ///   `Ctrl+Shift+/`).
    /// - A printable key on its own shows the character it types (`s`, `S`, `?`). Shifted
    ///   punctuation uses the US layout (`shift-/` → `?`).
    /// - A named key always writes its modifiers out (`Tab`, `Shift+Tab`, `Ctrl+Shift+Left`).
    ///
    /// Chord steps are separated by spaces (`Ctrl+X b`). Matching and identity are unaffected.
    pub fn label(&self) -> String {
        self.canonical
            .split(' ')
            .map(label_step)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Returns the stable config spelling of this binding, which always parses back to an equal
    /// binding.
    ///
    /// Modifiers are written `ctrl`, `alt`, `super`, `shift` in that order and joined to the key
    /// with `-`; keys are lowercase names (`enter`, `pageup`, `f5`, `space`), with the `-`, `+`
    /// and `,` keys written `minus`, `plus` and `comma` so no separator is ambiguous. Chord steps are
    /// separated by spaces. Unlike [`Self::canonical`], this format is a compatibility promise:
    /// applications can persist it without depending on display or identity formatting.
    pub fn to_source(&self) -> String {
        self.canonical_lowercase()
            .split(' ')
            .map(source_step)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Builds the one-step binding a key event stands for.
    ///
    /// Modifiers come only from what the event reports. A character's case never implies Shift:
    /// Caps Lock produces capitals without it, and legacy terminal encodings cannot report Shift
    /// alongside Ctrl at all, so `Char('A')` with Ctrl alone is `ctrl+a`. Raw control characters
    /// (`\x16`) become their Ctrl chord, and `BackTab` becomes `shift+tab`, matching how
    /// [`Self::matches_sequence`] treats the same events.
    /// With Shift held, a character uses the unshifted key when the host reports it.
    pub fn from_key_event(key: KeyEvent) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::from_combination(key_combination_from_event(key))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self::from_combination(key_combination_from_event(&key))
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_combination(combination: KeyCombination) -> Self {
        Self::from_steps(vec![combination])
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn from_combination(combination: KeyStep) -> Self {
        Self::from_steps(vec![combination])
    }

    fn from_steps(steps: Vec<KeyStep>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let canonical = steps
            .iter()
            .map(|s| canonicalize_combination(&s.to_string()))
            .collect::<Vec<_>>()
            .join(" ");
        #[cfg(target_arch = "wasm32")]
        let canonical = steps
            .iter()
            .map(|s| s.as_ref())
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            steps,
            canonical: Arc::from(canonical),
        }
    }

    fn matches_step(&self, step_index: usize, key: &KeyEvent) -> bool {
        self.steps.get(step_index).is_some_and(|step| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                *step == key_combination_from_event(*key)
            }
            #[cfg(target_arch = "wasm32")]
            {
                step.as_ref() == key_combination_from_event(key).as_ref()
            }
        })
    }
}

impl FromStr for KeyBinding {
    type Err = KeyBindingParseError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = raw.split_whitespace().collect();
        if parts.is_empty() {
            return Err(KeyBindingParseError::Invalid(raw.trim().to_string()));
        }

        let mut steps = Vec::with_capacity(parts.len());
        for part in &parts {
            steps.push(parse_key_combination(part)?);
        }

        Ok(Self::from_steps(steps))
    }
}

/// Formats the [`KeyBinding::label`].
impl fmt::Display for KeyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

impl KeyBindings {
    /// Create a binding set from individual bindings.
    pub fn from_bindings(bindings: impl IntoIterator<Item = KeyBinding>) -> Self {
        Self {
            bindings: bindings.into_iter().collect(),
        }
    }

    /// Returns true if no bindings are configured.
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// Returns the number of bindings.
    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Returns the first binding, if present.
    pub fn primary(&self) -> Option<&KeyBinding> {
        self.bindings.first()
    }

    /// Iterates over all bindings.
    pub fn iter(&self) -> impl Iterator<Item = &KeyBinding> {
        self.bindings.iter()
    }

    /// Returns canonical display text in lowercase.
    pub fn canonical_lowercase(&self) -> String {
        let mut bindings = self.bindings.iter();
        let Some(first) = bindings.next() else {
            return String::new();
        };

        let mut out = first.canonical_lowercase();
        for binding in bindings {
            out.push_str(" / ");
            out.push_str(&binding.canonical_lowercase());
        }
        out
    }

    /// Returns the alternatives' [`KeyBinding::label`]s joined with ` / `, dropping repeats after
    /// normalization (`?, shift-/` shows one `?`).
    pub fn label(&self) -> String {
        let mut unique = Vec::with_capacity(self.bindings.len());
        for binding in &self.bindings {
            let label = binding.label();
            if !unique.contains(&label) {
                unique.push(label);
            }
        }
        unique.join(" / ")
    }

    /// Returns the alternatives' [`KeyBinding::to_source`] spellings joined with `, `, which
    /// parses back to an equal set.
    pub fn to_source(&self) -> String {
        self.bindings
            .iter()
            .map(KeyBinding::to_source)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl FromStr for KeyBindings {
    type Err = KeyBindingParseError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let mut bindings = Vec::new();
        for candidate in raw.split(',') {
            let candidate = candidate.trim();
            if candidate.is_empty() {
                continue;
            }
            bindings.push(KeyBinding::from_str(candidate)?);
        }

        if bindings.is_empty() {
            return Err(KeyBindingParseError::Invalid(raw.trim().to_string()));
        }

        Ok(Self { bindings })
    }
}

/// Formats the [`KeyBindings::label`].
impl fmt::Display for KeyBindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

/// Parse one binding string and return its [`KeyBinding::label`].
pub fn format_binding(raw: &str) -> Result<String, KeyBindingParseError> {
    Ok(KeyBinding::from_str(raw)?.label())
}

/// Parse one binding string and return its lowercase canonical identity.
pub fn format_binding_lowercase(raw: &str) -> Result<String, KeyBindingParseError> {
    Ok(KeyBinding::from_str(raw)?.canonical_lowercase())
}

/// Parse comma-separated binding alternatives and return their [`KeyBindings::label`].
pub fn format_bindings(raw: &str) -> Result<String, KeyBindingParseError> {
    Ok(KeyBindings::from_str(raw)?.label())
}

/// Parse comma-separated binding alternatives and return their lowercase canonical identities.
pub fn format_bindings_lowercase(raw: &str) -> Result<String, KeyBindingParseError> {
    Ok(KeyBindings::from_str(raw)?.canonical_lowercase())
}

/// Canonical modifier prefixes, in canonical order.
const CANONICAL_MODIFIERS: [(&str, &str); 4] = [
    ("Ctrl+", "ctrl"),
    ("Alt+", "alt"),
    ("Super+", "super"),
    ("Shift+", "shift"),
];

/// Split one canonical step (`Ctrl+Shift+A`, `Alt++`, `+`) into modifier names and its key.
fn split_canonical_step(step: &str) -> (Vec<&'static str>, &str) {
    let mut rest = step;
    let mut modifiers = Vec::with_capacity(4);
    for (prefix, name) in CANONICAL_MODIFIERS {
        if let Some(stripped) = rest.strip_prefix(prefix)
            && !stripped.is_empty()
        {
            modifiers.push(name);
            rest = stripped;
        }
    }
    (modifiers, rest)
}

fn label_step(step: &str) -> String {
    let (mut modifiers, key) = split_canonical_step(step);
    let key = if key == "BackTab" {
        if !modifiers.contains(&"shift") {
            modifiers.push("shift");
        }
        "Tab".to_string()
    } else if key.chars().count() != 1 {
        key.to_string()
    } else if modifiers.iter().any(|modifier| *modifier != "shift") {
        // A keycap chord: case never encodes Shift and punctuation stays the physical key.
        key.to_string()
    } else {
        let shifted = modifiers.contains(&"shift");
        modifiers.clear();
        typed_character(key, shifted)
    };
    let mut parts = CANONICAL_MODIFIERS
        .iter()
        .filter(|(_, name)| modifiers.contains(name))
        .map(|(prefix, _)| prefix.trim_end_matches('+'))
        .collect::<Vec<_>>();
    parts.push(&key);
    parts.join("+")
}

/// The character a standalone printable key types. Canonical letters are uppercase, so an
/// unshifted letter is lowered back to what the key produces.
fn typed_character(key: &str, shifted: bool) -> String {
    if !shifted {
        return key.to_ascii_lowercase();
    }
    key.chars()
        .next()
        .and_then(shifted_us_layout_glyph)
        .map_or_else(|| key.to_string(), String::from)
}

fn source_step(step: &str) -> String {
    let mut rest = step;
    let mut parts = Vec::with_capacity(5);
    for (prefix, name) in CANONICAL_MODIFIERS {
        let prefix = prefix.to_ascii_lowercase();
        if let Some(stripped) = rest.strip_prefix(&prefix)
            && !stripped.is_empty()
        {
            parts.push(name);
            rest = stripped;
        }
    }
    parts.push(match rest {
        "-" => "minus",
        "+" => "plus",
        "," => "comma",
        key => key,
    });
    parts.join("-")
}

fn shifted_us_layout_glyph(key: char) -> Option<char> {
    Some(match key {
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        'a'..='z' | 'A'..='Z' => key.to_ascii_uppercase(),
        _ => return None,
    })
}

pub(crate) fn normalize_binding(raw: &str) -> String {
    // Chord steps are whitespace-separated. Within a step, `+` is a modifier
    // separator (`ctrl+c` → `ctrl-c`), except when the step is the plus key itself
    // (`+` / `plus` / `alt-plus` / `alt-+`) which must stay `Char('+')` for crokey.
    let mut normalized = raw
        .split_whitespace()
        .map(normalize_chord_step)
        .collect::<Vec<_>>()
        .join(" ");
    normalized = normalized.replace("super-", "cmd-");
    normalized = normalized.replace("command-", "cmd-");
    normalized = normalized.replace("meta-", "cmd-");
    normalized = normalized.replace("win-", "cmd-");
    normalized = normalized.replace("windows-", "cmd-");
    normalized = normalized.replace("control-", "ctrl-");
    normalized = normalized.replace("option-", "alt-");
    normalized = normalized.replace("page-up", "pageup");
    normalized = normalized.replace("page-down", "pagedown");
    normalized
}

fn normalize_chord_step(step: &str) -> String {
    let mut step = step.to_ascii_lowercase();
    if step == "+" || step == "plus" {
        return "+".to_string();
    }
    // `comma` names the `,` key so it can be written inside a comma-separated list.
    if step == "comma" {
        return ",".to_string();
    }
    for suffix in ["-comma", "+comma"] {
        if let Some(rest) = step.strip_suffix(suffix) {
            step = format!("{rest}-,");
            break;
        }
    }

    let (mods, plus_key) = if let Some(rest) = step.strip_suffix("-plus") {
        (rest, true)
    } else if let Some(rest) = step.strip_suffix("+plus") {
        (rest, true)
    } else if let Some(rest) = step.strip_suffix("-+") {
        (rest, true)
    } else if let Some(rest) = step.strip_suffix("++") {
        (rest, true)
    } else {
        (step.as_str(), false)
    };

    let mods = mods.replace('+', "-");
    if plus_key {
        if mods.is_empty() {
            "+".to_string()
        } else {
            format!("{mods}-+")
        }
    } else {
        mods
    }
}

pub(crate) fn is_none_binding(raw: &str) -> bool {
    matches!(
        normalize_binding(raw).as_str(),
        "none" | "unbind" | "disabled"
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn key_combination_from_event(key: KeyEvent) -> KeyStep {
    let normalized = normalize_shortcut_key(key);
    let ct_event = to_crokey_event(normalized);
    KeyCombination::from(ct_event)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn key_combination_from_event(key: &KeyEvent) -> KeyStep {
    let key = normalize_shortcut_key(*key);
    Arc::from(wasm_event_canonical(&key))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn to_crokey_event(key: KeyEvent) -> crossterm::event::KeyEvent {
    use crossterm::event::{KeyCode as CTKeyCode, KeyEventKind, KeyEventState, KeyModifiers};

    let mut mods = KeyModifiers::empty();
    if key.mods.ctrl {
        mods |= KeyModifiers::CONTROL;
    }
    if key.mods.alt {
        mods |= KeyModifiers::ALT;
    }
    if key.mods.shift {
        mods |= KeyModifiers::SHIFT;
    }
    if key.mods.super_key {
        mods |= KeyModifiers::SUPER;
    }
    if matches!(key.code, KeyCode::BackTab) {
        mods |= KeyModifiers::SHIFT;
    }

    let code = match key.code {
        KeyCode::Char(c) => CTKeyCode::Char(c.to_ascii_lowercase()),
        KeyCode::Enter => CTKeyCode::Enter,
        KeyCode::Esc => CTKeyCode::Esc,
        KeyCode::Tab => CTKeyCode::Tab,
        KeyCode::BackTab => CTKeyCode::Tab,
        KeyCode::Backspace => CTKeyCode::Backspace,
        KeyCode::Delete => CTKeyCode::Delete,
        KeyCode::Home => CTKeyCode::Home,
        KeyCode::End => CTKeyCode::End,
        KeyCode::PageUp => CTKeyCode::PageUp,
        KeyCode::PageDown => CTKeyCode::PageDown,
        KeyCode::Up => CTKeyCode::Up,
        KeyCode::Down => CTKeyCode::Down,
        KeyCode::Left => CTKeyCode::Left,
        KeyCode::Right => CTKeyCode::Right,
        KeyCode::Insert => CTKeyCode::Insert,
        KeyCode::F(n) => CTKeyCode::F(n),
        KeyCode::CapsLock => CTKeyCode::CapsLock,
        KeyCode::ScrollLock => CTKeyCode::ScrollLock,
        KeyCode::NumLock => CTKeyCode::NumLock,
        KeyCode::PrintScreen => CTKeyCode::PrintScreen,
        KeyCode::Pause => CTKeyCode::Pause,
        KeyCode::Menu => CTKeyCode::Menu,
        KeyCode::Media(_) | KeyCode::Modifier(_) | KeyCode::Unidentified => CTKeyCode::Null,
    };

    crossterm::event::KeyEvent {
        code,
        modifiers: mods,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn key_event_from_combination(
    combination: KeyCombination,
) -> Result<KeyEvent, KeyEventExpansionError> {
    use crokey::OneToThree;
    use crossterm::event::KeyCode as CtKeyCode;

    let combination = combination.normalized();
    let ct_code = match combination.codes {
        OneToThree::One(code) => code,
        _ => return Err(KeyEventExpansionError::MultiKeyCombination),
    };

    let mut mods = KeyMods::NONE;
    if combination
        .modifiers
        .contains(crossterm::event::KeyModifiers::CONTROL)
    {
        mods.ctrl = true;
    }
    if combination
        .modifiers
        .contains(crossterm::event::KeyModifiers::ALT)
    {
        mods.alt = true;
    }
    if combination
        .modifiers
        .contains(crossterm::event::KeyModifiers::SHIFT)
    {
        mods.shift = true;
    }
    if combination
        .modifiers
        .contains(crossterm::event::KeyModifiers::SUPER)
    {
        mods.super_key = true;
    }

    let code = match ct_code {
        CtKeyCode::Char(c) => KeyCode::Char(c),
        CtKeyCode::Enter => KeyCode::Enter,
        CtKeyCode::Esc => KeyCode::Esc,
        CtKeyCode::Tab if mods.shift => {
            mods.shift = false;
            KeyCode::BackTab
        }
        CtKeyCode::Tab => KeyCode::Tab,
        CtKeyCode::Backspace => KeyCode::Backspace,
        CtKeyCode::Delete => KeyCode::Delete,
        CtKeyCode::Home => KeyCode::Home,
        CtKeyCode::End => KeyCode::End,
        CtKeyCode::PageUp => KeyCode::PageUp,
        CtKeyCode::PageDown => KeyCode::PageDown,
        CtKeyCode::Up => KeyCode::Up,
        CtKeyCode::Down => KeyCode::Down,
        CtKeyCode::Left => KeyCode::Left,
        CtKeyCode::Right => KeyCode::Right,
        CtKeyCode::Insert => KeyCode::Insert,
        CtKeyCode::F(n) => KeyCode::F(n),
        other => {
            return Err(KeyEventExpansionError::UnsupportedKeyCode(format!(
                "{other:?}"
            )));
        }
    };

    Ok(synthesize_key_event(code, mods))
}

// Compiled on native under `test` as well, so the canonical-string path stays
// covered by `canonical_expansion_matches_native_expansion` instead of only ever
// being exercised on wasm.
#[cfg(any(target_arch = "wasm32", test))]
fn key_event_from_canonical(canonical: &str) -> Result<KeyEvent, KeyEventExpansionError> {
    // Canonical form joins mods with '+', so Char('+') renders as "+" / "Alt++".
    // Detect that before splitting so the key is not eaten as a separator.
    let plus_key = canonical == "+" || canonical.ends_with("++");
    let body = if canonical == "+" {
        ""
    } else if let Some(rest) = canonical.strip_suffix("++") {
        rest
    } else {
        canonical
    };

    let mut mods = KeyMods::NONE;
    let mut key_token = None;
    for part in body.split('+').filter(|part| !part.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" => mods.ctrl = true,
            "alt" => mods.alt = true,
            "cmd" | "super" => mods.super_key = true,
            "shift" => mods.shift = true,
            token if key_token.is_none() => key_token = Some(token.to_string()),
            _ => {
                return Err(KeyEventExpansionError::UnsupportedKeyCode(
                    canonical.to_string(),
                ));
            }
        }
    }
    if plus_key {
        key_token = Some("+".to_string());
    }
    let Some(token) = key_token else {
        return Err(KeyEventExpansionError::UnsupportedKeyCode(
            canonical.to_string(),
        ));
    };
    let code = match token.as_str() {
        "esc" | "escape" => KeyCode::Esc,
        "enter" | "return" => KeyCode::Enter,
        // BackTab already encodes the shift; keeping the modifier too would make
        // this disagree with the native expansion path.
        "tab" if mods.shift => {
            mods.shift = false;
            KeyCode::BackTab
        }
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "space" => KeyCode::Char(' '),
        "hyphen" | "minus" => KeyCode::Char('-'),
        "plus" => KeyCode::Char('+'),
        token if token.len() >= 2 && token.starts_with('f') && token[1..].parse::<u8>().is_ok() => {
            KeyCode::F(token[1..].parse().unwrap_or(1))
        }
        token if token.chars().count() == 1 => KeyCode::Char(token.chars().next().unwrap()),
        _ => {
            return Err(KeyEventExpansionError::UnsupportedKeyCode(
                canonical.to_string(),
            ));
        }
    };
    Ok(synthesize_key_event(code, mods))
}

fn synthesize_key_event(code: KeyCode, mods: KeyMods) -> KeyEvent {
    if mods.shift
        && let KeyCode::Char(base) = code
        && let Some(shifted) = shifted_us_layout_glyph(base)
    {
        return KeyEvent::new(KeyCode::Char(shifted), mods)
            .with_unshifted(Some(base.to_ascii_lowercase()));
    }
    KeyEvent::new(code, mods)
}

#[cfg(target_arch = "wasm32")]
fn wasm_event_canonical(key: &KeyEvent) -> String {
    if matches!(key.code, KeyCode::BackTab) {
        return canonicalize_combination(&normalize_binding("shift-tab"));
    }
    let mut raw = String::new();
    if key.mods.ctrl {
        raw.push_str("ctrl-");
    }
    if key.mods.alt {
        raw.push_str("alt-");
    }
    if key.mods.super_key {
        raw.push_str("cmd-");
    }
    if key.mods.shift {
        raw.push_str("shift-");
    }
    match key.code {
        KeyCode::Char(' ') => raw.push_str("space"),
        KeyCode::Char(c) if c.is_ascii_alphabetic() => raw.push(c.to_ascii_lowercase()),
        KeyCode::Char(c) => raw.push(c),
        KeyCode::Enter => raw.push_str("enter"),
        KeyCode::Esc => raw.push_str("esc"),
        KeyCode::Tab => raw.push_str("tab"),
        KeyCode::Backspace => raw.push_str("backspace"),
        KeyCode::Delete => raw.push_str("delete"),
        KeyCode::Insert => raw.push_str("insert"),
        KeyCode::Home => raw.push_str("home"),
        KeyCode::End => raw.push_str("end"),
        KeyCode::PageUp => raw.push_str("pageup"),
        KeyCode::PageDown => raw.push_str("pagedown"),
        KeyCode::Up => raw.push_str("up"),
        KeyCode::Down => raw.push_str("down"),
        KeyCode::Left => raw.push_str("left"),
        KeyCode::Right => raw.push_str("right"),
        KeyCode::F(n) => raw.push_str(&format!("f{n}")),
        KeyCode::BackTab => unreachable!("handled above"),
        other => raw.push_str(&format!("{other:?}").to_lowercase()),
    }
    canonicalize_combination(&normalize_binding(&raw))
}

fn normalize_shortcut_key(mut key: KeyEvent) -> KeyEvent {
    if key.mods.shift
        && let KeyCode::Char(_) = key.code
        && let Some(unshifted) = key.unshifted
    {
        key.code = KeyCode::Char(unshifted);
    }
    normalize_ctrl_char(key)
}

pub(crate) fn normalize_ctrl_char(key: KeyEvent) -> KeyEvent {
    if key.mods.ctrl || key.mods.alt || key.mods.shift || key.mods.super_key {
        return key;
    }
    let KeyCode::Char(c) = key.code else {
        return key;
    };
    let Some(letter) = ctrl_char_to_letter(c) else {
        return key;
    };
    KeyEvent {
        code: KeyCode::Char(letter),
        mods: KeyMods::CTRL,
        ..key
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_key_combination(raw: &str) -> Result<KeyStep, KeyBindingParseError> {
    let normalized = normalize_binding(raw);
    if normalized.is_empty() {
        return Err(KeyBindingParseError::Invalid(raw.trim().to_string()));
    }
    KeyCombination::from_str(&normalized)
        .map_err(|_err| KeyBindingParseError::Invalid(raw.trim().to_string()))
}

#[cfg(target_arch = "wasm32")]
fn parse_key_combination(raw: &str) -> Result<KeyStep, KeyBindingParseError> {
    let normalized = normalize_binding(raw);
    if normalized.is_empty() {
        return Err(KeyBindingParseError::Invalid(raw.trim().to_string()));
    }
    if !wasm_normalized_has_key(&normalized) {
        return Err(KeyBindingParseError::Invalid(raw.trim().to_string()));
    }
    Ok(Arc::from(canonicalize_combination(&normalized)))
}

#[cfg(target_arch = "wasm32")]
fn wasm_normalized_has_key(normalized: &str) -> bool {
    // Lone `-` / `+` split away under `-` tokenization; treat them as keys.
    if matches!(normalized, "-" | "+" | "minus" | "hyphen" | "plus") {
        return true;
    }
    const MODS: &[&str] = &["ctrl", "alt", "cmd", "shift"];
    let mut saw_non_mod = false;
    for token in normalized
        .split('-')
        .filter(|p| !p.is_empty())
        .map(|p| p.to_ascii_lowercase())
    {
        if MODS.contains(&token.as_str()) {
            continue;
        }
        saw_non_mod = true;
        break;
    }
    saw_non_mod
}

fn ctrl_char_to_letter(c: char) -> Option<char> {
    let code = c as u32;
    if (1..=26).contains(&code) {
        Some(((code as u8).saturating_sub(1) + b'a') as char)
    } else {
        None
    }
}

fn canonicalize_combination(raw: &str) -> String {
    let mut has_ctrl = false;
    let mut has_alt = false;
    let mut has_cmd = false;
    let mut has_shift = false;
    let mut key_tokens: Vec<String> = Vec::new();

    for token in raw
        .split('-')
        .filter(|part| !part.is_empty())
        .map(|part| part.to_ascii_lowercase())
    {
        match token.as_str() {
            "ctrl" => has_ctrl = true,
            "alt" => has_alt = true,
            "cmd" => has_cmd = true,
            "shift" => has_shift = true,
            _ => key_tokens.push(token),
        }
    }

    let mut parts = Vec::with_capacity(5);
    if has_ctrl {
        parts.push("Ctrl".to_string());
    }
    if has_alt {
        parts.push("Alt".to_string());
    }
    if has_cmd {
        parts.push("Super".to_string());
    }
    if has_shift {
        parts.push("Shift".to_string());
    }

    let key = display_key_name(&key_tokens.join("-"));
    if !key.is_empty() {
        parts.push(key);
    }

    parts.join("+")
}

fn display_key_name(raw: &str) -> String {
    if raw.len() >= 2
        && raw.starts_with('f')
        && raw[1..].chars().all(|ch| ch.is_ascii_digit())
        && raw[1..].parse::<u8>().is_ok()
    {
        return raw.to_ascii_uppercase();
    }

    match raw {
        "" => String::new(),
        "esc" | "escape" => "Esc".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "backtab" | "back-tab" => "BackTab".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "insert" => "Insert".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" | "page-up" => "PageUp".to_string(),
        "pagedown" | "page-down" => "PageDown".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        "space" => "Space".to_string(),
        "hyphen" | "minus" => "-".to_string(),
        "plus" => "+".to_string(),
        _ if raw.chars().count() == 1 => {
            let ch = raw.chars().next().unwrap_or_default();
            if ch.is_ascii_alphabetic() {
                ch.to_ascii_uppercase().to_string()
            } else {
                ch.to_string()
            }
        }
        _ => raw
            .split('-')
            .map(title_case_token)
            .collect::<Vec<_>>()
            .join("-"),
    }
}

fn title_case_token(token: &str) -> String {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::new();
    if first.is_ascii_alphabetic() {
        out.push(first.to_ascii_uppercase());
    } else {
        out.push(first);
    }
    out.push_str(chars.as_str());
    out
}

/// Result of feeding a key event into a [`ChordMatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChordResult<T> {
    /// No binding matched and no chord is pending.
    None,
    /// A binding was fully matched. Contains the associated value.
    Matched(T),
    /// The key is a valid prefix of one or more chord bindings. Waiting for more keys.
    Pending,
}

/// Stateful matcher for key chord sequences.
///
/// Tracks partial matches across multiple key events, allowing multi-key
/// chord bindings like "ctrl+x b" to be matched incrementally.
///
/// # Example
///
/// ```
/// use tui_lipan::prelude::{KeyBinding, KeyCode, KeyEvent, KeyMods};
/// use tui_lipan::{ChordMatcher, ChordResult};
/// use std::str::FromStr;
///
/// let mut matcher = ChordMatcher::new(vec![
///     (KeyBinding::from_str("ctrl+x b").unwrap(), "sidebar"),
///     (KeyBinding::from_str("ctrl+x l").unwrap(), "list"),
///     (KeyBinding::from_str("ctrl+q").unwrap(), "quit"),
/// ]);
///
/// let ctrl_x = KeyEvent::new(KeyCode::Char('x'), KeyMods::CTRL);
/// let b = KeyEvent::new(KeyCode::Char('b'), KeyMods::NONE);
///
/// assert_eq!(matcher.feed(&ctrl_x), ChordResult::Pending);
/// assert_eq!(matcher.feed(&b), ChordResult::Matched(&"sidebar"));
/// ```
pub struct ChordMatcher<T> {
    entries: Vec<(KeyBinding, T)>,
    /// Indices of entries with partial matches and how many steps have been matched.
    pending: Vec<(usize, usize)>,
}

impl<T> ChordMatcher<T> {
    /// Creates a new chord matcher from a list of (binding, value) pairs.
    pub fn new(entries: Vec<(KeyBinding, T)>) -> Self {
        Self {
            entries,
            pending: Vec::new(),
        }
    }

    /// Feeds a key event into the matcher, advancing chord state.
    ///
    /// Returns [`ChordResult::Matched`] when a binding is fully matched,
    /// [`ChordResult::Pending`] when waiting for more keys, or
    /// [`ChordResult::None`] when nothing matches.
    pub fn feed(&mut self, key: &KeyEvent) -> ChordResult<&T> {
        if self.pending.is_empty() {
            return self.try_fresh(key);
        }

        // Try to continue pending chords.
        let mut new_pending = Vec::new();
        for &(entry_idx, steps_matched) in &self.pending {
            let (binding, _) = &self.entries[entry_idx];
            if binding.matches_step(steps_matched, key) {
                if steps_matched + 1 == binding.step_count() {
                    self.pending.clear();
                    return ChordResult::Matched(&self.entries[entry_idx].1);
                }
                new_pending.push((entry_idx, steps_matched + 1));
            }
        }

        if !new_pending.is_empty() {
            self.pending = new_pending;
            return ChordResult::Pending;
        }

        // Nothing continued - reset and try this key as a fresh start.
        self.pending.clear();
        self.try_fresh(key)
    }

    /// Returns true if the matcher is waiting for more keys to complete a chord.
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Resets the matcher, discarding any partial chord state.
    pub fn reset(&mut self) {
        self.pending.clear();
    }

    fn try_fresh(&mut self, key: &KeyEvent) -> ChordResult<&T> {
        let mut first_single_match = None;

        for (idx, (binding, _)) in self.entries.iter().enumerate() {
            if binding.matches_step(0, key) {
                if binding.step_count() == 1 {
                    if first_single_match.is_none() {
                        first_single_match = Some(idx);
                    }
                } else {
                    self.pending.push((idx, 1));
                }
            }
        }

        // If there are pending chords, defer single-step matches.
        if !self.pending.is_empty() {
            return ChordResult::Pending;
        }

        if let Some(idx) = first_single_match {
            return ChordResult::Matched(&self.entries[idx].1);
        }

        ChordResult::None
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn normalizes_super_aliases() {
        let cmd = KeyBinding::from_str("cmd-p").expect("cmd binding parses");
        let super_key = KeyBinding::from_str("super-p").expect("super alias parses");
        let command = KeyBinding::from_str("command-p").expect("command alias parses");
        let meta = KeyBinding::from_str("meta-p").expect("meta alias parses");
        let win = KeyBinding::from_str("win-p").expect("win alias parses");

        assert_eq!(super_key, cmd);
        assert_eq!(command, cmd);
        assert_eq!(meta, cmd);
        assert_eq!(win, cmd);
    }

    #[test]
    fn normalizes_control_and_option_aliases() {
        let ctrl = KeyBinding::from_str("ctrl-p").expect("ctrl parses");
        let control = KeyBinding::from_str("control-p").expect("control alias parses");
        let alt = KeyBinding::from_str("alt-p").expect("alt parses");
        let option = KeyBinding::from_str("option-p").expect("option alias parses");

        assert_eq!(control, ctrl);
        assert_eq!(option, alt);
    }

    #[test]
    fn formats_bindings_canonically() {
        assert_eq!(format_binding("ctrl+shift+up").unwrap(), "Ctrl+Shift+Up");
        assert_eq!(format_binding("esc").unwrap(), "Esc");
        assert_eq!(format_binding("page-up").unwrap(), "PageUp");
        assert_eq!(format_binding("f12").unwrap(), "F12");
        assert_eq!(
            format_bindings("ctrl+d, ctrl+q").unwrap(),
            "Ctrl+D / Ctrl+Q"
        );
    }

    #[test]
    fn parses_and_displays_plus_and_minus_keys() {
        let plus = KeyBinding::from_str("+").expect("bare + parses");
        let plus_name = KeyBinding::from_str("plus").expect("plus name parses");
        let alt_plus = KeyBinding::from_str("alt-plus").expect("alt-plus parses");
        let alt_plus_glyph = KeyBinding::from_str("alt-+").expect("alt-+ parses");
        let minus = KeyBinding::from_str("-").expect("bare - parses");
        let minus_name = KeyBinding::from_str("minus").expect("minus parses");
        let hyphen = KeyBinding::from_str("hyphen").expect("hyphen parses");
        let shift_eq = KeyBinding::from_str("shift-=").expect("shift-= parses");

        assert_eq!(plus, plus_name);
        assert_eq!(alt_plus, alt_plus_glyph);
        assert_eq!(minus, minus_name);
        assert_eq!(minus, hyphen);

        assert_eq!(plus.canonical(), "+");
        assert_eq!(alt_plus.canonical(), "Alt++");
        assert_eq!(minus.canonical(), "-");
        assert_eq!(shift_eq.canonical(), "Shift+=");

        assert!(plus.matches_sequence(&[KeyEvent::new(KeyCode::Char('+'), KeyMods::default())]));
        assert!(alt_plus.matches_sequence(&[KeyEvent::new(
            KeyCode::Char('+'),
            KeyMods {
                alt: true,
                ..KeyMods::default()
            }
        )]));
        assert!(minus.matches_sequence(&[KeyEvent::new(KeyCode::Char('-'), KeyMods::default())]));
        assert!(shift_eq.matches_sequence(&[KeyEvent::new(
            KeyCode::Char('='),
            KeyMods {
                shift: true,
                ..KeyMods::default()
            }
        )]));
        assert!(!plus.matches_sequence(&[KeyEvent::new(
            KeyCode::Char('='),
            KeyMods {
                shift: true,
                ..KeyMods::default()
            }
        )]));
    }

    #[test]
    fn plus_keeps_modifier_separator_behavior() {
        assert_eq!(format_binding("ctrl+c").unwrap(), "Ctrl+C");
        assert_eq!(
            KeyBinding::from_str("ctrl+c").unwrap(),
            KeyBinding::from_str("ctrl-c").unwrap()
        );
    }

    #[test]
    fn key_binding_matches_function_key() {
        let binding = KeyBinding::from_str("f12").expect("binding parses");
        let key = KeyEvent::new(KeyCode::F(12), KeyMods::default());
        assert!(binding.matches_sequence(&[key]));
    }

    #[test]
    fn key_binding_matches_single_event() {
        let binding = KeyBinding::from_str("ctrl-c").expect("binding parses");
        let key = KeyEvent::new(
            KeyCode::Char('c'),
            KeyMods {
                ctrl: true,
                ..KeyMods::default()
            },
        );
        assert!(binding.matches_sequence(&[key]));
    }

    #[test]
    fn key_binding_expands_to_key_events() {
        let events = KeyBinding::from_str("ctrl-c")
            .expect("parses")
            .key_events()
            .expect("expands");
        assert_eq!(
            events,
            vec![KeyEvent::new(
                KeyCode::Char('c'),
                KeyMods {
                    ctrl: true,
                    ..KeyMods::default()
                }
            )]
        );

        let chord = KeyBinding::from_str("ctrl-x b")
            .expect("parses")
            .key_events()
            .expect("expands");
        assert_eq!(chord.len(), 2);
        assert_eq!(chord[0].code, KeyCode::Char('x'));
        assert!(chord[0].mods.ctrl);
        assert_eq!(chord[1].code, KeyCode::Char('b'));
    }

    #[test]
    fn key_binding_expands_shift_tab_to_backtab() {
        let events = KeyBinding::from_str("shift-tab")
            .expect("parses")
            .key_events()
            .expect("expands");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].code, KeyCode::BackTab);
        assert!(
            !events[0].mods.shift,
            "BackTab already encodes the shift, so it must not be reported twice"
        );
    }

    /// The wasm expansion path parses the canonical string rather than a structured
    /// combination, so it is covered here to keep the two implementations in step.
    #[test]
    fn canonical_expansion_matches_native_expansion() {
        for raw in [
            "ctrl-c",
            "shift-tab",
            "alt-enter",
            "f5",
            "esc",
            "space",
            "up",
            "pagedown",
            "+",
            "plus",
            "alt-plus",
            "-",
            "minus",
            "shift-=",
            "shift-a",
        ] {
            let binding = KeyBinding::from_str(raw).expect("parses");
            let native = binding.key_events().expect("native expands");
            let canonical =
                super::key_event_from_canonical(binding.canonical()).expect("canonical expands");
            assert_eq!(
                native,
                vec![canonical],
                "native and canonical expansion disagree for {raw:?}"
            );
        }
    }

    #[test]
    fn normalizes_raw_ctrl_chars_for_matching() {
        let binding = KeyBinding::from_str("ctrl-v").expect("binding parses");
        let key = KeyEvent::new(KeyCode::Char('\x16'), KeyMods::default());
        assert!(binding.matches_sequence(&[key]));
    }

    #[test]
    fn backtab_is_distinct_from_tab() {
        let tab = KeyBinding::from_str("tab").expect("tab parses");
        let backtab = KeyBinding::from_str("shift-tab").expect("shift-tab parses");

        assert_ne!(tab, backtab);
        assert!(tab.matches_sequence(&[KeyEvent::new(KeyCode::Tab, KeyMods::default())]));
        assert!(backtab.matches_sequence(&[KeyEvent::new(KeyCode::BackTab, KeyMods::default())]));
        assert!(!backtab.matches_sequence(&[KeyEvent::new(KeyCode::Tab, KeyMods::default())]));
    }

    #[test]
    fn rejects_invalid_bindings() {
        assert!(KeyBinding::from_str("").is_err());
        assert!(KeyBinding::from_str("ctrl-").is_err());
        assert!(KeyBindings::from_str(" , ").is_err());
    }

    #[test]
    fn formats_lowercase_variants() {
        assert_eq!(
            format_binding_lowercase("ctrl+shift+up").unwrap(),
            "ctrl+shift+up"
        );
        assert_eq!(format_binding_lowercase("Esc").unwrap(), "esc");
        assert_eq!(
            format_bindings_lowercase("ctrl+d, super+q").unwrap(),
            "ctrl+d / super+q"
        );
    }

    fn label(raw: &str) -> String {
        KeyBinding::from_str(raw).unwrap().label()
    }

    #[test]
    fn super_is_named_super_in_every_form() {
        let binding = KeyBinding::from_str("cmd-shift-p").unwrap();
        assert_eq!(binding.canonical(), "Super+Shift+P");
        assert_eq!(binding.label(), "Super+Shift+P");
        assert_eq!(binding.to_source(), "super-shift-p");
    }

    #[test]
    fn standalone_printable_keys_label_the_character_they_type() {
        assert_eq!(label("m"), "m");
        assert_eq!(label("shift-m"), "M");
        assert_eq!(label("shift-/"), "?");
        assert_eq!(label("?"), "?");
        assert_eq!(label("shift-1"), "!");
        assert_eq!(label("shift-0"), ")");
        assert_eq!(label("shift-`"), "~");
        assert_eq!(label("shift-="), "+");
        assert_eq!(label("shift-\\"), "|");
        assert_eq!(label("+"), "+");
        assert_eq!(label("minus"), "-");
    }

    #[test]
    fn modifier_chords_label_as_keycaps_with_explicit_shift() {
        assert_eq!(label("ctrl-a"), "Ctrl+A");
        assert_eq!(label("ctrl-shift-a"), "Ctrl+Shift+A");
        assert_eq!(label("alt-shift-w"), "Alt+Shift+W");
        assert_eq!(label("ctrl-alt-shift-e"), "Ctrl+Alt+Shift+E");
        // The physical key, not a US-layout guess at what Shift makes of it.
        assert_eq!(label("ctrl-shift-/"), "Ctrl+Shift+/");
        assert_eq!(label("alt-shift-3"), "Alt+Shift+3");
        assert_eq!(label("ctrl-plus"), "Ctrl++");
    }

    #[test]
    fn named_keys_label_with_explicit_modifiers() {
        assert_eq!(label("tab"), "Tab");
        assert_eq!(label("shift-tab"), "Shift+Tab");
        assert_eq!(label("ctrl-shift-left"), "Ctrl+Shift+Left");
        assert_eq!(label("page-up"), "PageUp");
        assert_eq!(label("f12"), "F12");
        assert_eq!(label("ctrl-space"), "Ctrl+Space");
        let backtab = KeyBinding::from_key_event(KeyEvent::new(KeyCode::BackTab, KeyMods::NONE));
        assert_eq!(backtab.label(), "Shift+Tab");
    }

    #[test]
    fn labels_join_chord_steps_and_deduplicate_alternatives() {
        assert_eq!(label("ctrl-a shift-s"), "Ctrl+A S");
        assert_eq!(label("ctrl-x b"), "Ctrl+X b");
        let aliases = KeyBindings::from_str("?, shift-/ , shift-m, m").unwrap();
        assert_eq!(aliases.label(), "? / M / m");
        assert_eq!(aliases.to_string(), "? / M / m");
    }

    #[test]
    fn held_modifier_labels_prefix_the_finished_chord() {
        let held = KeyMods {
            ctrl: true,
            shift: true,
            ..KeyMods::NONE
        };
        assert_eq!(KeyMods::NONE.label(), "");
        assert_eq!(held.label(), "Ctrl+Shift");
        assert_eq!(KeyMods::SUPER.label(), "Super");
        assert!(label("ctrl-shift-a").starts_with(&format!("{}+", held.label())));
    }

    #[test]
    fn source_spelling_is_stable_and_parses_back() {
        for (raw, source) in [
            ("super-w", "super-w"),
            ("cmd+w", "super-w"),
            ("meta-shift-p", "super-shift-p"),
            ("shift-ctrl-a", "ctrl-shift-a"),
            ("alt-shift-/", "alt-shift-/"),
            ("ctrl-a ctrl-minus", "ctrl-a ctrl-minus"),
            ("ctrl--", "ctrl-minus"),
            ("ctrl-+", "ctrl-plus"),
            ("-", "minus"),
            ("+", "plus"),
            ("ctrl-space", "ctrl-space"),
            ("shift-tab", "shift-tab"),
            ("page-down", "pagedown"),
            ("f5", "f5"),
            ("Esc", "esc"),
            ("?", "?"),
        ] {
            let binding = KeyBinding::from_str(raw).unwrap();
            assert_eq!(binding.to_source(), source, "{raw}");
            assert_eq!(KeyBinding::from_str(source).unwrap(), binding, "{source}");
        }
        let set = KeyBindings::from_str("cmd-w, ctrl-a x").unwrap();
        assert_eq!(set.to_source(), "super-w, ctrl-a x");
        assert_eq!(KeyBindings::from_str(&set.to_source()).unwrap(), set);
    }

    #[test]
    fn comma_key_source_does_not_collide_with_the_alternatives_separator() {
        let comma = KeyBinding::from_key_event(KeyEvent::new(KeyCode::Char(','), KeyMods::NONE));
        let ctrl_comma =
            KeyBinding::from_key_event(KeyEvent::new(KeyCode::Char(','), KeyMods::CTRL));
        let chord = KeyBinding::from_str("ctrl-x comma").unwrap();
        assert_eq!(comma, KeyBinding::from_str(",").unwrap());
        assert_eq!(ctrl_comma, KeyBinding::from_str("ctrl-,").unwrap());
        assert_eq!(chord.label(), "Ctrl+X ,");

        for (binding, source) in [
            (&comma, "comma"),
            (&ctrl_comma, "ctrl-comma"),
            (&chord, "ctrl-x comma"),
        ] {
            assert_eq!(binding.to_source(), source);
            assert_eq!(&KeyBinding::from_str(source).unwrap(), binding, "{source}");
        }

        let set = KeyBindings::from_bindings([comma, ctrl_comma, chord]);
        assert_eq!(set.to_source(), "comma, ctrl-comma, ctrl-x comma");
        assert_eq!(KeyBindings::from_str(&set.to_source()).unwrap(), set);
    }

    #[test]
    fn key_events_record_only_reported_modifiers() {
        let event = |code, mods| KeyBinding::from_key_event(KeyEvent::new(code, mods));
        let ctrl_shift = KeyMods {
            ctrl: true,
            shift: true,
            ..KeyMods::NONE
        };
        assert_eq!(
            event(KeyCode::Char('A'), ctrl_shift),
            KeyBinding::from_str("ctrl-shift-a").unwrap()
        );
        // Case alone is not Shift: Caps Lock, or a legacy encoding that cannot report it.
        assert_eq!(
            event(KeyCode::Char('A'), KeyMods::CTRL),
            KeyBinding::from_str("ctrl-a").unwrap()
        );
        assert_eq!(
            event(KeyCode::Char('A'), KeyMods::NONE),
            KeyBinding::from_str("a").unwrap()
        );
        assert_eq!(
            event(KeyCode::Char('\x16'), KeyMods::NONE),
            KeyBinding::from_str("ctrl-v").unwrap()
        );
        assert_eq!(
            event(KeyCode::BackTab, KeyMods::NONE),
            KeyBinding::from_str("shift-tab").unwrap()
        );
        let recorded = event(KeyCode::Char('w'), KeyMods::SUPER);
        assert!(recorded.matches_sequence(&[KeyEvent::new(KeyCode::Char('w'), KeyMods::SUPER)]));
    }

    #[test]
    fn shifted_shortcuts_match_and_record_the_unshifted_key() {
        let alt_shift = KeyMods {
            alt: true,
            shift: true,
            ..KeyMods::NONE
        };
        for (shifted, unshifted, binding) in [('?', '/', "alt-shift-/"), ('@', '2', "alt-shift-2")]
        {
            let key =
                KeyEvent::new(KeyCode::Char(shifted), alt_shift).with_unshifted(Some(unshifted));
            let binding = KeyBinding::from_str(binding).unwrap();
            assert!(binding.matches_sequence(&[key]), "{binding}");
            assert_eq!(KeyBinding::from_key_event(key), binding);
        }
    }

    #[test]
    fn bindings_conflict_when_equal_or_one_prefixes_the_other() {
        let binding = |raw: &str| KeyBinding::from_str(raw).unwrap();
        assert!(binding("ctrl-x").conflicts_with(&binding("ctrl-x")));
        assert!(binding("ctrl-x").conflicts_with(&binding("ctrl-x b")));
        assert!(binding("ctrl-x b").conflicts_with(&binding("ctrl-x")));
        assert!(binding("ctrl+x b").conflicts_with(&binding("ctrl-x b c")));
        assert!(!binding("ctrl-x b").conflicts_with(&binding("ctrl-x c")));
        assert!(!binding("alt-w").conflicts_with(&binding("alt-e")));
        assert!(!binding("a").conflicts_with(&binding("shift-a")));
    }

    // --- Chord support ---

    #[test]
    fn parses_chord_binding() {
        let chord = KeyBinding::from_str("ctrl+x b").expect("chord parses");
        assert!(chord.is_chord());
        assert_eq!(chord.step_count(), 2);
        assert_eq!(chord.canonical(), "Ctrl+X B");
    }

    #[test]
    fn chord_matches_sequence() {
        let chord = KeyBinding::from_str("ctrl+x b").expect("chord parses");
        let events = [
            KeyEvent::new(
                KeyCode::Char('x'),
                KeyMods {
                    ctrl: true,
                    ..KeyMods::default()
                },
            ),
            KeyEvent::new(KeyCode::Char('b'), KeyMods::default()),
        ];
        assert!(chord.matches_sequence(&events));
    }

    #[test]
    fn formats_chord_binding() {
        assert_eq!(format_binding("ctrl+x b").unwrap(), "Ctrl+X b");
        assert_eq!(format_binding_lowercase("ctrl+x b").unwrap(), "ctrl+x b");
    }

    #[test]
    fn formats_chord_with_alternatives() {
        assert_eq!(
            format_bindings("ctrl+x b, ctrl+q").unwrap(),
            "Ctrl+X b / Ctrl+Q"
        );
    }

    #[test]
    fn chord_display_three_steps() {
        let chord = KeyBinding::from_str("ctrl+x a b").expect("three-step chord parses");
        assert_eq!(chord.step_count(), 3);
        assert_eq!(chord.canonical(), "Ctrl+X A B");
    }

    #[test]
    fn single_binding_is_not_chord() {
        let single = KeyBinding::from_str("ctrl+c").expect("single parses");
        assert!(!single.is_chord());
        assert_eq!(single.step_count(), 1);
    }

    #[test]
    fn chord_equality() {
        let a = KeyBinding::from_str("ctrl+x b").expect("a parses");
        let b = KeyBinding::from_str("ctrl-x b").expect("b parses");
        assert_eq!(a, b);
    }

    // --- ChordMatcher ---

    fn ctrl_key(c: char) -> KeyEvent {
        KeyEvent::new(
            KeyCode::Char(c),
            KeyMods {
                ctrl: true,
                ..KeyMods::default()
            },
        )
    }

    fn plain_key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyMods::default())
    }

    #[test]
    fn chord_matcher_single_step() {
        let mut matcher =
            ChordMatcher::new(vec![(KeyBinding::from_str("ctrl+q").unwrap(), "quit")]);

        assert_eq!(matcher.feed(&ctrl_key('q')), ChordResult::Matched(&"quit"));
        assert_eq!(matcher.feed(&plain_key('x')), ChordResult::None);
    }

    #[test]
    fn chord_matcher_two_step_chord() {
        let mut matcher = ChordMatcher::new(vec![
            (KeyBinding::from_str("ctrl+x b").unwrap(), "sidebar"),
            (KeyBinding::from_str("ctrl+x l").unwrap(), "list"),
        ]);

        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        assert_eq!(
            matcher.feed(&plain_key('b')),
            ChordResult::Matched(&"sidebar")
        );

        // Second chord
        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        assert_eq!(matcher.feed(&plain_key('l')), ChordResult::Matched(&"list"));
    }

    #[test]
    fn chord_matcher_resets_on_wrong_second_key() {
        let mut matcher =
            ChordMatcher::new(vec![(KeyBinding::from_str("ctrl+x b").unwrap(), "sidebar")]);

        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        // Wrong second key - should reset
        assert_eq!(matcher.feed(&plain_key('z')), ChordResult::None);
        assert!(!matcher.is_pending());
    }

    #[test]
    fn chord_matcher_prefix_defers_single_match() {
        let mut matcher = ChordMatcher::new(vec![
            (KeyBinding::from_str("ctrl+x").unwrap(), "cut"),
            (KeyBinding::from_str("ctrl+x b").unwrap(), "sidebar"),
        ]);

        // ctrl+x matches "cut" but also starts "ctrl+x b" - should be Pending
        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        // b completes the chord
        assert_eq!(
            matcher.feed(&plain_key('b')),
            ChordResult::Matched(&"sidebar")
        );
    }

    #[test]
    fn chord_matcher_wrong_continuation_tries_fresh() {
        let mut matcher = ChordMatcher::new(vec![
            (KeyBinding::from_str("ctrl+x b").unwrap(), "sidebar"),
            (KeyBinding::from_str("ctrl+q").unwrap(), "quit"),
        ]);

        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        // ctrl+q doesn't continue the chord, but it IS a fresh match
        assert_eq!(matcher.feed(&ctrl_key('q')), ChordResult::Matched(&"quit"));
    }

    #[test]
    fn chord_matcher_manual_reset() {
        let mut matcher =
            ChordMatcher::new(vec![(KeyBinding::from_str("ctrl+x b").unwrap(), "sidebar")]);

        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        assert!(matcher.is_pending());
        matcher.reset();
        assert!(!matcher.is_pending());
    }
}
