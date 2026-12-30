//! Public keybinding parsing, matching, and formatting utilities.

mod step;

use crate::core::event::{KeyCode, KeyEvent, KeyMods, MouseEvent};
use rustc_hash::FxHashMap;
use std::borrow::Borrow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroUsize;
use std::str::FromStr;
use std::sync::Arc;
pub(crate) use step::{KeyStep, MouseTrigger};

/// One parsed shortcut, possibly a multi-key chord (e.g. "ctrl+x b").
///
/// A step can also be mouse input, such as "alt-wheelup" or "mouseback".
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
    /// The step presses several key codes at once.
    #[error("multi-key combinations cannot be expanded into a single key event")]
    MultiKeyCombination,
    /// The step is mouse input, or a recorded event uses a key outside the shortcut vocabulary.
    #[error("unsupported key code for event expansion: {0}")]
    UnsupportedKeyCode(String),
}

impl KeyBinding {
    /// Returns true when this binding matches the given sequence of key events.
    pub fn matches_sequence(&self, events: &[KeyEvent]) -> bool {
        self.steps
            .iter()
            .copied()
            .eq(events.iter().copied().map(KeyStep::from_event))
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
        self.steps.iter().map(KeyStep::key_event).collect()
    }

    /// The first `steps` keys of this binding, or `None` when `steps` is zero or longer than it.
    ///
    /// `ctrl+x g c` has the prefixes `ctrl+x` and `ctrl+x g`.
    pub fn prefix(&self, steps: usize) -> Option<KeyBinding> {
        (1..=self.steps.len())
            .contains(&steps)
            .then(|| Self::from_steps(self.steps[..steps].to_vec()))
    }

    /// Returns true when this binding begins with every step of `prefix`, including when the two
    /// are equal.
    pub fn starts_with(&self, prefix: &KeyBinding) -> bool {
        self.steps.starts_with(&prefix.steps)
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
    /// - A printable key with any modifier other than Shift shows all modifiers explicitly.
    ///   ASCII letters use uppercase regardless of Shift (`Ctrl+A`, `Ctrl+Shift+A`,
    ///   `Ctrl+Shift+/`).
    /// - A printable key on its own shows the character it types (`s`, `S`, `?`). Shifted
    ///   punctuation uses the US layout (`shift-/` → `?`). With no mapped glyph,
    ///   the label keeps Shift explicit (`shift-ł` → `Shift+ł`).
    /// - A named key always writes its modifiers out (`Tab`, `Shift+Tab`, `Ctrl+Shift+Left`).
    ///
    /// Chord steps are separated by spaces (`Ctrl+X b`). Matching and identity are unaffected.
    /// [`set_modifier_names`](crate::set_modifier_names) can show Alt and Super as `Option` and
    /// `Cmd`.
    pub fn label(&self) -> String {
        self.steps
            .iter()
            .map(KeyStep::label)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Returns the stable config spelling of this binding. Parsed bindings always round-trip.
    /// Events outside the shortcut vocabulary, such as media keys, have no config spelling.
    ///
    /// Modifiers are written `ctrl`, `alt`, `super`, `hyper`, `metakey`, `shift` in order and joined
    /// to the key with `-`. Keys use lowercase names (`enter`, `pageup`, `f5`, `space`), with the `-`, `+`
    /// and `,` keys written `minus`, `plus` and `comma` so no separator is ambiguous. Chord steps are
    /// separated by spaces. Unlike [`Self::canonical`], this format is a compatibility promise:
    /// applications can persist it without depending on display or identity formatting.
    pub fn to_source(&self) -> String {
        self.steps
            .iter()
            .map(KeyStep::source)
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
        Self::from_steps(vec![KeyStep::from_event(key)])
    }

    /// Builds the one-step binding a mouse event stands for: a notch of the wheel, or a press of
    /// the middle, a side or an extra button.
    ///
    /// A [`MouseEvent`] never carries a horizontal wheel, so `wheelleft` and `wheelright` come only
    /// from [`KeyCapture::on_mouse_binding`](crate::prelude::KeyCapture::on_mouse_binding).
    ///
    /// Returns `None` for anything else. The left and right buttons act on what is under the
    /// pointer and cannot be bound.
    pub fn from_mouse_event(mouse: &MouseEvent) -> Option<Self> {
        KeyStep::from_mouse_event(mouse).map(Self::from_step)
    }

    pub(crate) fn from_step(step: KeyStep) -> Self {
        Self::from_steps(vec![step])
    }

    pub(crate) fn single_step(&self) -> Option<KeyStep> {
        match self.steps.as_slice() {
            [step] => Some(*step),
            _ => None,
        }
    }

    fn from_steps(steps: Vec<KeyStep>) -> Self {
        let canonical = steps
            .iter()
            .map(KeyStep::canonical)
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            steps,
            canonical: Arc::from(canonical),
        }
    }
}

impl FromStr for KeyBinding {
    type Err = KeyBindingParseError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let mut steps = Vec::new();
        for part in raw.split_whitespace() {
            let step = KeyStep::parse(part)
                .ok_or_else(|| KeyBindingParseError::Invalid(part.to_string()))?;
            steps.push(step);
        }
        if steps.is_empty() {
            return Err(KeyBindingParseError::Invalid(raw.trim().to_string()));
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

/// Bind one key using the same normalization as [`KeyBinding::from_key_event`].
impl From<KeyCode> for KeyBindings {
    fn from(code: KeyCode) -> Self {
        Self::from_bindings([KeyBinding::from_key_event(KeyEvent::new(
            code,
            KeyMods::NONE,
        ))])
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

pub(crate) fn is_none_binding(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "none" | "unbind" | "disabled"
    )
}

pub(crate) fn normalize_ctrl_char(key: KeyEvent) -> KeyEvent {
    if !key.mods.is_empty() {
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

fn ctrl_char_to_letter(c: char) -> Option<char> {
    let code = c as u32;
    if (1..=26).contains(&code) {
        Some(((code as u8).saturating_sub(1) + b'a') as char)
    } else {
        None
    }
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

// Prefix zero is the root. An edge can both complete a binding and start a longer chord.
#[derive(Clone, Copy, Default)]
struct ChordEdge {
    child: usize,
    value: Option<NonZeroUsize>,
}

type ChordKey = (usize, KeyStep);

enum ChordIndex {
    // At a handful of edges a contiguous scan costs less than hashing the step.
    Small(Vec<(ChordKey, ChordEdge)>),
    Large(FxHashMap<ChordKey, ChordEdge>),
}

impl ChordIndex {
    fn lookup(&self, prefix: usize, step: KeyStep) -> Option<ChordEdge> {
        let key = (prefix, step);
        match self {
            Self::Small(edges) => edges.iter().find(|(k, _)| *k == key).map(|(_, edge)| *edge),
            Self::Large(edges) => edges.get(&key).copied(),
        }
    }

    fn mentions(&self, step: KeyStep) -> bool {
        match self {
            Self::Small(edges) => edges.iter().any(|((_, s), _)| *s == step),
            Self::Large(edges) => edges.keys().any(|(_, s)| *s == step),
        }
    }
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
    index: ChordIndex,
    values: Vec<T>,
    prefix: usize,
    pending: Vec<KeyStep>,
}

impl<T> ChordMatcher<T> {
    /// Creates a new chord matcher from a list of (binding, value) pairs.
    pub fn new(entries: Vec<(KeyBinding, T)>) -> Self {
        Self::from_bindings(entries)
    }

    pub(crate) fn from_bindings<B: Borrow<KeyBinding>>(
        entries: impl IntoIterator<Item = (B, T)>,
    ) -> Self {
        let entries = entries.into_iter();
        let capacity = entries.size_hint().0;
        let mut edges =
            FxHashMap::<_, ChordEdge>::with_capacity_and_hasher(capacity, Default::default());
        let mut values = Vec::with_capacity(capacity);
        let mut next_prefix = 0;
        for (binding, value) in entries {
            values.push(value);
            let Some((&last, steps)) = binding.borrow().steps.split_last() else {
                continue;
            };
            let mut prefix = 0;
            for &step in steps {
                let edge = edges.entry((prefix, step)).or_default();
                if edge.child == 0 {
                    next_prefix += 1;
                    edge.child = next_prefix;
                }
                prefix = edge.child;
            }
            // The first complete binding wins, even if later ones share its prefix.
            let edge = edges.entry((prefix, last)).or_default();
            if edge.value.is_none() {
                edge.value = NonZeroUsize::new(values.len());
            }
        }
        Self {
            index: if edges.len() <= 8 {
                ChordIndex::Small(edges.into_iter().collect())
            } else {
                ChordIndex::Large(edges)
            },
            values,
            prefix: 0,
            pending: Vec::new(),
        }
    }

    /// Feeds a key event into the matcher, advancing chord state.
    ///
    /// Returns [`ChordResult::Matched`] when a binding is fully matched,
    /// [`ChordResult::Pending`] when waiting for more keys, or
    /// [`ChordResult::None`] when nothing matches.
    pub fn feed(&mut self, key: &KeyEvent) -> ChordResult<&T> {
        if self.values.is_empty() {
            return ChordResult::None;
        }
        self.advance(KeyStep::from_event(*key), true)
    }

    /// Feeds a key that may only continue the pending chord, never start a new one.
    ///
    /// Returns [`ChordResult::None`] and resets the matcher when the key continues no pending
    /// chord, or when none is pending. Use it when a mismatching key must go elsewhere, such as
    /// to a focused widget, instead of opening an unrelated chord.
    pub fn continue_chord(&mut self, key: &KeyEvent) -> ChordResult<&T> {
        if !self.is_pending() {
            return ChordResult::None;
        }
        self.advance(KeyStep::from_event(*key), false)
    }

    /// Feeds a mouse event into the matcher, advancing chord state.
    ///
    /// Works as [`Self::feed`], except that mouse input no binding takes, such as motion or a
    /// scroll, returns [`ChordResult::None`] and leaves a pending chord waiting for its next key.
    /// A [`MouseEvent`] never carries a horizontal wheel, so nothing here matches `wheelleft` or
    /// `wheelright`. Shortcuts of registered commands do.
    pub fn feed_mouse(&mut self, mouse: &MouseEvent) -> ChordResult<&T> {
        match KeyStep::from_mouse_event(mouse) {
            Some(step) if self.accepts(step) => self.advance(step, true),
            _ => ChordResult::None,
        }
    }

    /// Whether `step` continues the pending chord, or matches or starts a binding of its own.
    pub(crate) fn accepts(&self, step: KeyStep) -> bool {
        self.index.lookup(self.prefix, step).is_some() || self.index.lookup(0, step).is_some()
    }

    /// Whether `step` is a part of any binding, wherever in it.
    pub(crate) fn mentions(&self, step: KeyStep) -> bool {
        self.index.mentions(step)
    }

    /// Rebuilt with other bindings, take up the chord pending in `previous` if they still
    /// continue it.
    pub(crate) fn resume(&mut self, previous: &Self) {
        self.reset();
        for &step in &previous.pending {
            if !matches!(self.advance(step, false), ChordResult::Pending) {
                self.reset();
                return;
            }
        }
    }

    pub(crate) fn advance(&mut self, step: KeyStep, restart: bool) -> ChordResult<&T> {
        let mut edge = self.index.lookup(self.prefix, step);
        if edge.is_none() && restart && self.is_pending() {
            self.reset();
            edge = self.index.lookup(0, step);
        }
        let Some(edge) = edge else {
            self.reset();
            return ChordResult::None;
        };
        // A fresh chord defers a competing single key. On continuation, completion wins.
        if let Some(value) = edge.value
            && (self.is_pending() || edge.child == 0)
        {
            self.reset();
            return ChordResult::Matched(&self.values[value.get() - 1]);
        }
        self.prefix = edge.child;
        self.pending.push(step);
        ChordResult::Pending
    }

    /// Look up an entire binding from a fresh prefix, rejecting a shorter
    /// command firing early or a final step that only starts a longer chord.
    pub(crate) fn resolve_binding(&mut self, binding: &KeyBinding) -> Option<&T> {
        self.reset();
        let (last, prefix) = binding.steps.split_last()?;
        for &step in prefix {
            if !matches!(self.advance(step, false), ChordResult::Pending) {
                return None;
            }
        }
        match self.advance(*last, false) {
            ChordResult::Matched(value) => Some(value),
            _ => None,
        }
    }

    /// Returns true if the matcher is waiting for more keys to complete a chord.
    pub fn is_pending(&self) -> bool {
        self.prefix != 0
    }

    pub(crate) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// The keys accepted so far while a chord is pending, or `None` when none is.
    pub fn pending_prefix(&self) -> Option<KeyBinding> {
        self.is_pending()
            .then(|| KeyBinding::from_steps(self.pending.clone()))
    }

    /// Resets the matcher, discarding any partial chord state.
    pub fn reset(&mut self) {
        self.prefix = 0;
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continue_chord_never_starts_another_chord() {
        let mut matcher = ChordMatcher::new(vec![
            (KeyBinding::from_str("ctrl+g b").unwrap(), "branch"),
            (KeyBinding::from_str("a b").unwrap(), "typed"),
        ]);
        let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyMods::CTRL);
        let a = KeyEvent::new(KeyCode::Char('a'), KeyMods::NONE);
        let b = KeyEvent::new(KeyCode::Char('b'), KeyMods::NONE);

        assert_eq!(matcher.continue_chord(&a), ChordResult::None);
        assert_eq!(matcher.feed(&ctrl_g), ChordResult::Pending);
        assert_eq!(matcher.continue_chord(&a), ChordResult::None);
        assert!(!matcher.is_pending());
        assert_eq!(matcher.feed(&ctrl_g), ChordResult::Pending);
        assert_eq!(matcher.continue_chord(&b), ChordResult::Matched(&"branch"));
    }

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

    #[test]
    fn expanded_keys_match_and_record_as_the_original_binding() {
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
            "backtab",
            "alt-ins",
            "return",
            "escape",
            "f35",
        ] {
            let binding = KeyBinding::from_str(raw).expect("parses");
            let events = binding.key_events().expect("expands");
            assert!(binding.matches_sequence(&events), "{raw}");
            assert_eq!(KeyBinding::from_key_event(events[0]), binding, "{raw}");
        }
    }

    #[test]
    fn simultaneous_codes_are_unordered_and_cannot_replay_as_a_chord() {
        let binding = KeyBinding::from_str("ctrl-b-a").unwrap();
        assert_eq!(binding, KeyBinding::from_str("ctrl-a-b").unwrap());
        assert_ne!(binding, KeyBinding::from_str("ctrl-a b").unwrap());
        assert_eq!(
            binding.key_events(),
            Err(KeyEventExpansionError::MultiKeyCombination)
        );
        assert!(KeyBinding::from_str("a-b-c-d").is_err());
    }

    #[test]
    fn canonical_meta_prefix_keeps_its_identity_in_a_chord() {
        let prefix = KeyBinding::from_str("metakey-x").unwrap();
        let step = prefix.canonical_lowercase();
        let chord = KeyBinding::from_str(&format!("{step} {step}")).unwrap();
        let meta = KeyEvent::new(
            KeyCode::Char('x'),
            KeyMods {
                meta: true,
                ..KeyMods::NONE
            },
        );
        let super_key = KeyEvent::new(KeyCode::Char('x'), KeyMods::SUPER);
        assert!(chord.matches_sequence(&[meta, meta]));
        assert!(!chord.matches_sequence(&[super_key, super_key]));
        assert_eq!(prefix.canonical(), "MetaKey+X");
        assert_eq!(prefix.label(), "Meta+X");
        assert_eq!(
            KeyBinding::from_str("meta-x").unwrap().canonical(),
            "Super+X"
        );
    }

    #[test]
    fn recorded_shortcuts_distinguish_extended_modifiers() {
        let event = KeyEvent::new(
            KeyCode::Char('x'),
            KeyMods {
                hyper: true,
                meta: true,
                ..KeyMods::NONE
            },
        );
        let recorded = KeyBinding::from_key_event(event);
        assert!(!recorded.matches_sequence(&[plain_key('x')]));
        assert_eq!(
            KeyBinding::from_str(&recorded.to_source()).unwrap(),
            recorded
        );
        assert_eq!(recorded.key_events().unwrap(), [event]);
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
        assert!(KeyBinding::from_str("f0").is_err());
        assert!(KeyBinding::from_str("f36").is_err());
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

        let unicode = KeyBindings::from_str("ł, shift-ł, é, shift-é").unwrap();
        assert_eq!(unicode.label(), "ł / Shift+ł / é / Shift+é");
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
            ("ctrl+page+up", "ctrl-pageup"),
            ("page+down", "pagedown"),
            ("ctrl+back+tab", "ctrl-shift-tab"),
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
    fn chord_completion_beats_longer_continuations_in_binding_order() {
        let mut matcher = ChordMatcher::new(vec![
            ("g h i".parse().unwrap(), "longer"),
            ("g h".parse().unwrap(), "first"),
            ("g h".parse().unwrap(), "duplicate"),
            ("g j k".parse().unwrap(), "other"),
        ]);

        assert_eq!(matcher.feed(&plain_key('g')), ChordResult::Pending);
        assert_eq!(matcher.feed(&plain_key('j')), ChordResult::Pending);
        assert_eq!(matcher.pending_prefix(), Some("g j".parse().unwrap()));
        // A mismatch can restart at the root on the same event.
        assert_eq!(matcher.feed(&plain_key('g')), ChordResult::Pending);
        assert_eq!(
            matcher.continue_chord(&plain_key('h')),
            ChordResult::Matched(&"first")
        );
        assert!(!matcher.is_pending());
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

    #[test]
    fn mouse_bindings_parse_record_and_round_trip() {
        use crate::core::event::{MouseButton, MouseKind};

        let mouse = |kind, mods| MouseEvent {
            x: 1,
            y: 1,
            kind,
            mods,
        };
        let down = MouseKind::Down;
        for (raw, event, source, label) in [
            (
                "Alt+Wheel-Up",
                mouse(MouseKind::ScrollUp, KeyMods::ALT),
                "alt-wheelup",
                "Alt+WheelUp",
            ),
            (
                "wheel-click",
                mouse(down(MouseButton::Middle), KeyMods::NONE),
                "mousemiddle",
                "MouseMiddle",
            ),
            (
                "ctrl-mouse-back",
                mouse(down(MouseButton::Back), KeyMods::CTRL),
                "ctrl-mouseback",
                "Ctrl+MouseBack",
            ),
            (
                "mouse-11",
                mouse(down(MouseButton::Button11), KeyMods::NONE),
                "mouse11",
                "Mouse11",
            ),
        ] {
            let binding = KeyBinding::from_str(raw).unwrap();
            assert_eq!(KeyBinding::from_mouse_event(&event), Some(binding.clone()));
            assert_eq!(binding.to_source(), source);
            assert_eq!(binding.label(), label);
            assert_eq!(KeyBinding::from_str(source).unwrap(), binding);
            assert!(binding.key_events().is_err());
        }

        // The left and right buttons act on what is under the pointer.
        for kind in [down(MouseButton::Left), down(MouseButton::Right)] {
            assert_eq!(
                KeyBinding::from_mouse_event(&mouse(kind, KeyMods::ALT)),
                None
            );
        }
        for raw in ["mouse-left", "alt-mouse-right", "wheel", "mouse-back-x"] {
            assert!(KeyBinding::from_str(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn mouse_input_joins_chords_and_leaves_others_alone() {
        use crate::core::event::MouseKind;

        let mouse = |kind| MouseEvent {
            x: 1,
            y: 1,
            kind,
            mods: KeyMods::NONE,
        };
        let mut matcher = ChordMatcher::new(vec![(
            KeyBinding::from_str("ctrl+x wheelup").unwrap(),
            "up",
        )]);
        assert_eq!(
            matcher.feed_mouse(&mouse(MouseKind::ScrollUp)),
            ChordResult::None
        );
        assert_eq!(matcher.feed(&ctrl_key('x')), ChordResult::Pending);
        for passed_by in [MouseKind::Moved, MouseKind::ScrollDown] {
            assert_eq!(matcher.feed_mouse(&mouse(passed_by)), ChordResult::None);
        }
        assert_eq!(
            matcher.feed_mouse(&mouse(MouseKind::ScrollUp)),
            ChordResult::Matched(&"up")
        );
    }
}
