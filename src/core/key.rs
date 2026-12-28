//! Keys: what was pressed, where it sits, what it typed, and which modifiers were held.

use std::sync::atomic::{AtomicBool, Ordering};

/// Key modifiers.
///
/// Shortcuts compare these exactly. Which physical side was held is in [`ModifierSides`] and the
/// lock states in [`KeyLocks`], so neither changes what a shortcut matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyMods {
    /// Control modifier.
    pub ctrl: bool,
    /// Alt modifier.
    pub alt: bool,
    /// Shift modifier.
    pub shift: bool,
    /// Super modifier (Windows/Command).
    pub super_key: bool,
    /// Hyper modifier, which some terminals report.
    pub hyper: bool,
    /// Meta modifier, which some terminals report apart from Alt.
    pub meta: bool,
}

impl KeyMods {
    /// No modifiers.
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        super_key: false,
        hyper: false,
        meta: false,
    };

    /// Shift modifier only.
    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };

    /// Control modifier only.
    pub const CTRL: Self = Self {
        ctrl: true,
        ..Self::NONE
    };

    /// Alt modifier only.
    pub const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };

    /// Super modifier only.
    pub const SUPER: Self = Self {
        super_key: true,
        ..Self::NONE
    };

    /// Returns true when no modifiers are set.
    pub fn is_empty(&self) -> bool {
        !self.ctrl && !self.alt && !self.shift && !self.super_key && !self.hyper && !self.meta
    }

    /// The held modifiers in the order [`KeyBinding::label`](crate::input::KeyBinding::label)
    /// writes them (`Ctrl+Alt+Super+Shift`), or an empty string when none are held.
    ///
    /// A shortcut recorder can show `Ctrl+Shift+` while keys are held and the finished
    /// `Ctrl+Shift+A` label afterwards without the modifiers reordering.
    ///
    /// Alt and Super follow the names chosen with [`set_modifier_names`].
    pub fn label(&self) -> String {
        self.label_with(ModifierNames::current(), "Meta")
    }

    pub(crate) fn label_with(&self, names: ModifierNames, meta_name: &str) -> String {
        [
            (self.ctrl, "Ctrl"),
            (self.alt, names.alt()),
            (self.super_key, names.super_key()),
            (self.hyper, "Hyper"),
            (self.meta, meta_name),
            (self.shift, "Shift"),
        ]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect::<Vec<_>>()
        .join("+")
    }
}

/// What shortcut labels call the Alt and Super keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModifierNames {
    /// `Alt` and `Super`.
    #[default]
    Standard,
    /// `Option` and `Cmd`, as on a Mac keyboard.
    Mac,
}

static MAC_MODIFIER_NAMES: AtomicBool = AtomicBool::new(false);

impl ModifierNames {
    /// The names for the system the app was built for: [`Self::Mac`] on macOS and
    /// [`Self::Standard`] elsewhere.
    pub const fn native() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Standard
        }
    }

    /// The names labels use now.
    pub fn current() -> Self {
        if MAC_MODIFIER_NAMES.load(Ordering::Relaxed) {
            Self::Mac
        } else {
            Self::Standard
        }
    }

    /// What the Alt key is called.
    pub const fn alt(self) -> &'static str {
        match self {
            Self::Standard => "Alt",
            Self::Mac => "Option",
        }
    }

    /// What the Super key is called.
    pub const fn super_key(self) -> &'static str {
        match self {
            Self::Standard => "Super",
            Self::Mac => "Cmd",
        }
    }
}

/// Choose the modifier names every shortcut label in this process uses.
///
/// Call it once before starting the app, usually with [`ModifierNames::native`]. It changes
/// display text only: [`KeyMods::label`] and the labels of
/// [`KeyBinding`](crate::input::KeyBinding) and [`KeyBindings`](crate::input::KeyBindings).
/// Parsing, matching, canonical strings and config spelling stay the same.
pub fn set_modifier_names(names: ModifierNames) {
    MAC_MODIFIER_NAMES.store(names == ModifierNames::Mac, Ordering::Relaxed);
}

/// Which physical key of a modifier pair is held. `Unknown` means the host did not say, or the
/// modifier is not held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModifierSide {
    /// No side is known.
    #[default]
    Unknown,
    /// Only the left key is held.
    Left,
    /// Only the right key is held. For Alt this includes AltGr.
    Right,
    /// Both keys are held.
    Both,
}

impl ModifierSide {
    /// The side held once `left` and `right` are known to be up or down.
    pub const fn from_held(left: bool, right: bool) -> Self {
        match (left, right) {
            (true, false) => Self::Left,
            (false, true) => Self::Right,
            (true, true) => Self::Both,
            (false, false) => Self::Unknown,
        }
    }

    /// Whether the right key is known to be held.
    pub const fn right(self) -> bool {
        matches!(self, Self::Right | Self::Both)
    }
}

/// The physical side of each held modifier, where the host knows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ModifierSides {
    /// Shift.
    pub shift: ModifierSide,
    /// Control.
    pub ctrl: ModifierSide,
    /// Alt. Right includes AltGr.
    pub alt: ModifierSide,
    /// Super.
    pub super_key: ModifierSide,
}

impl ModifierSides {
    /// No side known.
    pub const UNKNOWN: Self = Self {
        shift: ModifierSide::Unknown,
        ctrl: ModifierSide::Unknown,
        alt: ModifierSide::Unknown,
        super_key: ModifierSide::Unknown,
    };
}

/// Lock keys that were on during a key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyLocks {
    /// Caps Lock.
    pub caps_lock: bool,
    /// Num Lock.
    pub num_lock: bool,
}

/// What a key did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyEventKind {
    /// It went down.
    #[default]
    Press,
    /// It is held down and repeats.
    Repeat,
    /// It came up.
    Release,
}

/// A modifier key on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModifierKey {
    /// Left Shift.
    LeftShift,
    /// Right Shift.
    RightShift,
    /// Left Control.
    LeftControl,
    /// Right Control.
    RightControl,
    /// Left Alt.
    LeftAlt,
    /// Right Alt, where it is not AltGr.
    RightAlt,
    /// Left Super: the Windows or Command key.
    LeftSuper,
    /// Right Super.
    RightSuper,
    /// Left Hyper.
    LeftHyper,
    /// Right Hyper.
    RightHyper,
    /// Left Meta.
    LeftMeta,
    /// Right Meta.
    RightMeta,
    /// AltGr (ISO level 3 shift).
    AltGraph,
    /// ISO level 5 shift.
    IsoLevel5Shift,
}

/// A media key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKey {
    /// Play.
    Play,
    /// Pause.
    Pause,
    /// Play or pause.
    PlayPause,
    /// Play backwards.
    Reverse,
    /// Stop.
    Stop,
    /// Fast forward.
    FastForward,
    /// Rewind.
    Rewind,
    /// Next track.
    TrackNext,
    /// Previous track.
    TrackPrevious,
    /// Record.
    Record,
    /// Lower the volume.
    LowerVolume,
    /// Raise the volume.
    RaiseVolume,
    /// Mute.
    MuteVolume,
}

/// Key code: what the key means in the active layout, with Shift applied. A keypad key has the
/// code of what it types or does (`Char('5')`, `Enter`, `Left`); its
/// [physical key](KeyEvent::physical) tells it came from the keypad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// A unicode character.
    Char(char),
    /// Insert.
    Insert,
    /// Enter.
    Enter,
    /// Escape.
    Esc,
    /// Tab.
    Tab,
    /// Shift+Tab.
    BackTab,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Arrow left.
    Left,
    /// Arrow right.
    Right,
    /// Function key, F1 to F35.
    F(u8),
    /// Caps Lock.
    CapsLock,
    /// Scroll Lock.
    ScrollLock,
    /// Num Lock.
    NumLock,
    /// Print Screen.
    PrintScreen,
    /// Pause.
    Pause,
    /// The context menu key.
    Menu,
    /// A media key.
    Media(MediaKey),
    /// A modifier on its own.
    Modifier(ModifierKey),
    /// A key the host could not name. Its event still tells the modifiers held.
    Unidentified,
}

impl KeyCode {
    /// Whether apps see this key through focus and shortcuts when it goes down: text, editing,
    /// navigation and function keys. Modifiers on their own, lock, system and media keys reach
    /// only a handler that asks for every key event.
    pub const fn is_dispatched(self) -> bool {
        !matches!(
            self,
            Self::CapsLock
                | Self::ScrollLock
                | Self::NumLock
                | Self::PrintScreen
                | Self::Pause
                | Self::Menu
                | Self::Media(_)
                | Self::Modifier(_)
                | Self::Unidentified
        )
    }
}

/// A key's position on the keyboard, whatever the layout: the [W3C UI Events `code`] of a US
/// keyboard key in that place. Shortcuts that depend on where a key is (`WASD`) use it.
///
/// [W3C UI Events `code`]: https://www.w3.org/TR/uievents-code/
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum PhysicalKey {
    Backquote,
    Backslash,
    BracketLeft,
    BracketRight,
    Comma,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Equal,
    IntlBackslash,
    IntlRo,
    IntlYen,
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Minus,
    Period,
    Quote,
    Semicolon,
    Slash,
    AltLeft,
    AltRight,
    Backspace,
    CapsLock,
    ContextMenu,
    ControlLeft,
    ControlRight,
    Enter,
    SuperLeft,
    SuperRight,
    ShiftLeft,
    ShiftRight,
    Space,
    Tab,
    Convert,
    KanaMode,
    Lang1,
    Lang2,
    Lang3,
    Lang4,
    Lang5,
    NonConvert,
    Delete,
    End,
    Help,
    Home,
    Insert,
    PageDown,
    PageUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    NumLock,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadComma,
    NumpadDecimal,
    NumpadDivide,
    NumpadEnter,
    NumpadEqual,
    NumpadMultiply,
    NumpadSubtract,
    Escape,
    Fn,
    PrintScreen,
    ScrollLock,
    Pause,
    MediaPlayPause,
    MediaStop,
    MediaTrackNext,
    MediaTrackPrevious,
    AudioVolumeDown,
    AudioVolumeMute,
    AudioVolumeUp,
    /// A function key, F1 to F35.
    F(u8),
}

impl PhysicalKey {
    /// The key a [W3C UI Events `code`] names, such as `"KeyA"` or `"Numpad5"`. Browsers report
    /// these as `KeyboardEvent.code`.
    ///
    /// [W3C UI Events `code`]: https://www.w3.org/TR/uievents-code/
    pub fn from_code(code: &str) -> Option<Self> {
        if let Some(number) = code.strip_prefix('F')
            && let Ok(number) = number.parse::<u8>()
        {
            return (1..=35).contains(&number).then_some(Self::F(number));
        }
        Self::CODES
            .iter()
            .find_map(|&(name, key)| (name == code).then_some(key))
    }

    const CODES: &[(&str, Self)] = &[
        ("Backquote", Self::Backquote),
        ("Backslash", Self::Backslash),
        ("BracketLeft", Self::BracketLeft),
        ("BracketRight", Self::BracketRight),
        ("Comma", Self::Comma),
        ("Digit0", Self::Digit0),
        ("Digit1", Self::Digit1),
        ("Digit2", Self::Digit2),
        ("Digit3", Self::Digit3),
        ("Digit4", Self::Digit4),
        ("Digit5", Self::Digit5),
        ("Digit6", Self::Digit6),
        ("Digit7", Self::Digit7),
        ("Digit8", Self::Digit8),
        ("Digit9", Self::Digit9),
        ("Equal", Self::Equal),
        ("IntlBackslash", Self::IntlBackslash),
        ("IntlRo", Self::IntlRo),
        ("IntlYen", Self::IntlYen),
        ("KeyA", Self::KeyA),
        ("KeyB", Self::KeyB),
        ("KeyC", Self::KeyC),
        ("KeyD", Self::KeyD),
        ("KeyE", Self::KeyE),
        ("KeyF", Self::KeyF),
        ("KeyG", Self::KeyG),
        ("KeyH", Self::KeyH),
        ("KeyI", Self::KeyI),
        ("KeyJ", Self::KeyJ),
        ("KeyK", Self::KeyK),
        ("KeyL", Self::KeyL),
        ("KeyM", Self::KeyM),
        ("KeyN", Self::KeyN),
        ("KeyO", Self::KeyO),
        ("KeyP", Self::KeyP),
        ("KeyQ", Self::KeyQ),
        ("KeyR", Self::KeyR),
        ("KeyS", Self::KeyS),
        ("KeyT", Self::KeyT),
        ("KeyU", Self::KeyU),
        ("KeyV", Self::KeyV),
        ("KeyW", Self::KeyW),
        ("KeyX", Self::KeyX),
        ("KeyY", Self::KeyY),
        ("KeyZ", Self::KeyZ),
        ("Minus", Self::Minus),
        ("Period", Self::Period),
        ("Quote", Self::Quote),
        ("Semicolon", Self::Semicolon),
        ("Slash", Self::Slash),
        ("AltLeft", Self::AltLeft),
        ("AltRight", Self::AltRight),
        ("Backspace", Self::Backspace),
        ("CapsLock", Self::CapsLock),
        ("ContextMenu", Self::ContextMenu),
        ("ControlLeft", Self::ControlLeft),
        ("ControlRight", Self::ControlRight),
        ("Enter", Self::Enter),
        ("MetaLeft", Self::SuperLeft),
        ("MetaRight", Self::SuperRight),
        ("ShiftLeft", Self::ShiftLeft),
        ("ShiftRight", Self::ShiftRight),
        ("Space", Self::Space),
        ("Tab", Self::Tab),
        ("Convert", Self::Convert),
        ("KanaMode", Self::KanaMode),
        ("Lang1", Self::Lang1),
        ("Lang2", Self::Lang2),
        ("Lang3", Self::Lang3),
        ("Lang4", Self::Lang4),
        ("Lang5", Self::Lang5),
        ("NonConvert", Self::NonConvert),
        ("Delete", Self::Delete),
        ("End", Self::End),
        ("Help", Self::Help),
        ("Home", Self::Home),
        ("Insert", Self::Insert),
        ("PageDown", Self::PageDown),
        ("PageUp", Self::PageUp),
        ("ArrowDown", Self::ArrowDown),
        ("ArrowLeft", Self::ArrowLeft),
        ("ArrowRight", Self::ArrowRight),
        ("ArrowUp", Self::ArrowUp),
        ("NumLock", Self::NumLock),
        ("Numpad0", Self::Numpad0),
        ("Numpad1", Self::Numpad1),
        ("Numpad2", Self::Numpad2),
        ("Numpad3", Self::Numpad3),
        ("Numpad4", Self::Numpad4),
        ("Numpad5", Self::Numpad5),
        ("Numpad6", Self::Numpad6),
        ("Numpad7", Self::Numpad7),
        ("Numpad8", Self::Numpad8),
        ("Numpad9", Self::Numpad9),
        ("NumpadAdd", Self::NumpadAdd),
        ("NumpadComma", Self::NumpadComma),
        ("NumpadDecimal", Self::NumpadDecimal),
        ("NumpadDivide", Self::NumpadDivide),
        ("NumpadEnter", Self::NumpadEnter),
        ("NumpadEqual", Self::NumpadEqual),
        ("NumpadMultiply", Self::NumpadMultiply),
        ("NumpadSubtract", Self::NumpadSubtract),
        ("Escape", Self::Escape),
        ("Fn", Self::Fn),
        ("PrintScreen", Self::PrintScreen),
        ("ScrollLock", Self::ScrollLock),
        ("Pause", Self::Pause),
        ("MediaPlayPause", Self::MediaPlayPause),
        ("MediaStop", Self::MediaStop),
        ("MediaTrackNext", Self::MediaTrackNext),
        ("MediaTrackPrevious", Self::MediaTrackPrevious),
        ("AudioVolumeDown", Self::AudioVolumeDown),
        ("AudioVolumeMute", Self::AudioVolumeMute),
        ("AudioVolumeUp", Self::AudioVolumeUp),
        ("OSLeft", Self::SuperLeft),
        ("OSRight", Self::SuperRight),
    ];

    /// What the key types on a US layout without modifiers, for the keys that type. Terminals
    /// report it as a key's base layout key.
    pub const fn us_char(self) -> Option<char> {
        use PhysicalKey as P;
        Some(match self {
            P::Backquote => '`',
            P::Backslash => '\\',
            P::BracketLeft => '[',
            P::BracketRight => ']',
            P::Comma => ',',
            P::Digit0 => '0',
            P::Digit1 => '1',
            P::Digit2 => '2',
            P::Digit3 => '3',
            P::Digit4 => '4',
            P::Digit5 => '5',
            P::Digit6 => '6',
            P::Digit7 => '7',
            P::Digit8 => '8',
            P::Digit9 => '9',
            P::Equal => '=',
            P::KeyA => 'a',
            P::KeyB => 'b',
            P::KeyC => 'c',
            P::KeyD => 'd',
            P::KeyE => 'e',
            P::KeyF => 'f',
            P::KeyG => 'g',
            P::KeyH => 'h',
            P::KeyI => 'i',
            P::KeyJ => 'j',
            P::KeyK => 'k',
            P::KeyL => 'l',
            P::KeyM => 'm',
            P::KeyN => 'n',
            P::KeyO => 'o',
            P::KeyP => 'p',
            P::KeyQ => 'q',
            P::KeyR => 'r',
            P::KeyS => 's',
            P::KeyT => 't',
            P::KeyU => 'u',
            P::KeyV => 'v',
            P::KeyW => 'w',
            P::KeyX => 'x',
            P::KeyY => 'y',
            P::KeyZ => 'z',
            P::Minus => '-',
            P::Period => '.',
            P::Quote => '\'',
            P::Semicolon => ';',
            P::Slash => '/',
            P::Space => ' ',
            _ => return None,
        })
    }
}

/// The text a key typed: one or a few characters, at most [`KeyText::CAPACITY`] bytes. Longer
/// text, as an input method commits, arrives as text of its own and not with a key.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct KeyText {
    len: u8,
    bytes: [u8; Self::CAPACITY],
}

impl KeyText {
    /// The most bytes a key's text holds.
    pub const CAPACITY: usize = 15;

    /// No text.
    pub const EMPTY: Self = Self {
        len: 0,
        bytes: [0; Self::CAPACITY],
    };

    /// `text`, or `None` when it is longer than [`KeyText::CAPACITY`] bytes.
    pub fn new(text: &str) -> Option<Self> {
        let len = text.len();
        if len > Self::CAPACITY {
            return None;
        }
        let mut bytes = [0; Self::CAPACITY];
        bytes[..len].copy_from_slice(text.as_bytes());
        Some(Self {
            len: len as u8,
            bytes,
        })
    }

    /// One character.
    pub fn from_char(ch: char) -> Self {
        let mut bytes = [0; Self::CAPACITY];
        let len = ch.encode_utf8(&mut bytes).len();
        Self {
            len: len as u8,
            bytes,
        }
    }

    /// The text.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl std::fmt::Debug for KeyText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

/// A keyboard event.
///
/// Common pitfall: matching only `key.code` ignores modifiers. Prefer
/// `key.is(...)` for plain-key checks or `key.is_with(...)` for exact
/// key+modifier combinations.
///
/// Focus and shortcuts see presses and repeats of [dispatched](KeyCode::is_dispatched) keys.
/// Releases, modifiers on their own and lock keys reach only a handler that asks for every key
/// event, such as a terminal pane whose program asked for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct KeyEvent {
    /// Key code.
    pub code: KeyCode,
    /// Modifiers.
    pub mods: KeyMods,
    /// Whether the key went down, repeats, or came up.
    pub kind: KeyEventKind,
    /// Where the key is, whatever the layout, when the host knows.
    pub physical: Option<PhysicalKey>,
    /// What the key types in the active layout without any modifier, when the host knows: `a` for
    /// `Shift+A`, `5` for a keypad 5. Terminal panes report it as the key's code, and tell from it
    /// whether Shift was spent on typing.
    pub unshifted: Option<char>,
    /// The text the key typed, with Shift and dead keys applied. Empty for keys that type none,
    /// and when Ctrl, Alt or Super turned the key into a shortcut.
    pub text: KeyText,
    /// Which side of each held modifier is down, when the host knows.
    pub sides: ModifierSides,
    /// The lock keys that were on.
    pub locks: KeyLocks,
}

impl KeyEvent {
    /// A press of `code` with `mods`, with nothing else known.
    pub const fn new(code: KeyCode, mods: KeyMods) -> Self {
        Self {
            code,
            mods,
            kind: KeyEventKind::Press,
            physical: None,
            unshifted: None,
            text: KeyText::EMPTY,
            sides: ModifierSides::UNKNOWN,
            locks: KeyLocks {
                caps_lock: false,
                num_lock: false,
            },
        }
    }

    /// This event, as `kind`.
    #[must_use]
    pub const fn with_kind(mut self, kind: KeyEventKind) -> Self {
        self.kind = kind;
        self
    }

    /// This event, with the key at `physical`.
    #[must_use]
    pub const fn with_physical(mut self, physical: Option<PhysicalKey>) -> Self {
        self.physical = physical;
        self
    }

    /// This event, with the key typing `unshifted` without Shift.
    #[must_use]
    pub const fn with_unshifted(mut self, unshifted: Option<char>) -> Self {
        self.unshifted = unshifted;
        self
    }

    /// This event, having typed `text`.
    #[must_use]
    pub const fn with_text(mut self, text: KeyText) -> Self {
        self.text = text;
        self
    }

    /// This event, with modifiers held on `sides`.
    #[must_use]
    pub const fn with_sides(mut self, sides: ModifierSides) -> Self {
        self.sides = sides;
        self
    }

    /// This event, with `locks` on.
    #[must_use]
    pub const fn with_locks(mut self, locks: KeyLocks) -> Self {
        self.locks = locks;
        self
    }

    /// Whether focus and shortcuts see this event: a press or repeat of a
    /// [dispatched](KeyCode::is_dispatched) key.
    pub const fn is_dispatched(&self) -> bool {
        !matches!(self.kind, KeyEventKind::Release) && self.code.is_dispatched()
    }

    /// Map unshifted h/j/k/l held with only physical left Alt to arrow directions.
    /// Unknown Alt, right Alt (including AltGr), and both Alt keys do not match.
    pub fn left_alt_arrow(&self) -> Option<KeyCode> {
        if !self.mods.alt
            || self.sides.alt != ModifierSide::Left
            || self.mods.ctrl
            || self.mods.shift
            || self.mods.super_key
            || self.mods.hyper
            || self.mods.meta
        {
            return None;
        }
        match self.code {
            KeyCode::Char('h') => Some(KeyCode::Left),
            KeyCode::Char('j') => Some(KeyCode::Down),
            KeyCode::Char('k') => Some(KeyCode::Up),
            KeyCode::Char('l') => Some(KeyCode::Right),
            _ => None,
        }
    }

    /// Whether `other` is the same chord: the same code and modifiers, whatever else differs, as
    /// a press and its repeats.
    pub(crate) fn same_chord(&self, other: &Self) -> bool {
        self.code == other.code && self.mods == other.mods
    }

    /// Returns true when this key matches `code` with no modifiers.
    pub fn is(&self, code: KeyCode) -> bool {
        self.code == code && self.mods.is_empty()
    }

    /// Returns true when this key matches `code` with exactly `mods`.
    pub fn is_with(&self, code: KeyCode, mods: KeyMods) -> bool {
        self.code == code && self.mods == mods
    }

    /// Formats the key event into a readable string (e.g., "Ctrl+E" or "ctrl+e").
    ///
    /// If `lowercase` is true, the resulting string will be in lowercase.
    pub fn to_formatted_string(&self, lowercase: bool) -> String {
        let mut parts = Vec::new();

        if self.mods.ctrl {
            parts.push("Ctrl");
        }
        if self.mods.alt {
            parts.push("Alt");
        }
        if self.mods.super_key {
            parts.push("Super");
        }
        if self.mods.hyper {
            parts.push("Hyper");
        }
        if self.mods.meta {
            parts.push("Meta");
        }
        if self.mods.shift {
            parts.push("Shift");
        }

        let code_str = key_code_name(self.code);
        parts.push(&code_str);

        let result = parts.join("+");
        if lowercase {
            result.to_lowercase()
        } else {
            result
        }
    }
}

fn key_code_name(code: KeyCode) -> String {
    let name = match code {
        KeyCode::Char(' ') => "Space",
        KeyCode::Char(c) => return c.to_uppercase().to_string(),
        KeyCode::F(n) => return format!("F{n}"),
        KeyCode::Insert => "Insert",
        KeyCode::Enter => "Enter",
        KeyCode::Esc => "Esc",
        KeyCode::Tab => "Tab",
        KeyCode::BackTab => "BackTab",
        KeyCode::Backspace => "Backspace",
        KeyCode::Delete => "Delete",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::PageUp => "PageUp",
        KeyCode::PageDown => "PageDown",
        KeyCode::Up => "Up",
        KeyCode::Down => "Down",
        KeyCode::Left => "Left",
        KeyCode::Right => "Right",
        KeyCode::CapsLock => "CapsLock",
        KeyCode::ScrollLock => "ScrollLock",
        KeyCode::NumLock => "NumLock",
        KeyCode::PrintScreen => "PrintScreen",
        KeyCode::Pause => "Pause",
        KeyCode::Menu => "Menu",
        KeyCode::Media(key) => return format!("Media{key:?}"),
        KeyCode::Modifier(key) => return format!("{key:?}"),
        KeyCode::Unidentified => "Unidentified",
    };
    name.to_string()
}

impl std::fmt::Display for KeyEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_formatted_string(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_key_event_formatting() {
        let key1 = KeyEvent::new(KeyCode::Char('e'), KeyMods::CTRL);
        assert_eq!(key1.to_formatted_string(false), "Ctrl+E");
        assert_eq!(key1.to_formatted_string(true), "ctrl+e");
        assert_eq!(key1.to_string(), "Ctrl+E");

        let key2 = KeyEvent::new(
            KeyCode::Enter,
            KeyMods {
                ctrl: true,
                alt: true,
                shift: true,
                ..KeyMods::NONE
            },
        );
        assert_eq!(key2.to_formatted_string(false), "Ctrl+Alt+Shift+Enter");
        assert_eq!(key2.to_formatted_string(true), "ctrl+alt+shift+enter");

        assert_eq!(
            KeyEvent::new(KeyCode::Char(' '), KeyMods::NONE).to_string(),
            "Space"
        );
        assert_eq!(
            KeyEvent::new(KeyCode::F(12), KeyMods::NONE).to_formatted_string(true),
            "f12"
        );
    }

    #[test]
    fn test_key_event_matching_helpers_and_mod_constants() {
        let plain_enter = KeyEvent::new(KeyCode::Enter, KeyMods::NONE);
        assert!(plain_enter.is(KeyCode::Enter));
        assert!(plain_enter.is_with(KeyCode::Enter, KeyMods::NONE));

        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyMods::SHIFT);
        assert!(!shift_enter.is(KeyCode::Enter));
        assert!(shift_enter.is_with(KeyCode::Enter, KeyMods::SHIFT));
        assert!(!shift_enter.is_with(KeyCode::Enter, KeyMods::NONE));

        assert!(KeyMods::NONE.is_empty());
        assert!(!KeyMods::SHIFT.is_empty());
    }

    #[test]
    fn sides_and_locks_do_not_change_what_a_shortcut_matches() {
        let key = KeyEvent::new(KeyCode::Char('a'), KeyMods::CTRL)
            .with_sides(ModifierSides {
                ctrl: ModifierSide::Right,
                ..ModifierSides::UNKNOWN
            })
            .with_locks(KeyLocks {
                caps_lock: true,
                num_lock: true,
            });
        assert!(key.is_with(KeyCode::Char('a'), KeyMods::CTRL));
    }

    #[test]
    fn physical_keys_parse_from_w3c_codes() {
        assert_eq!(PhysicalKey::from_code("KeyQ"), Some(PhysicalKey::KeyQ));
        assert_eq!(
            PhysicalKey::from_code("MetaLeft"),
            Some(PhysicalKey::SuperLeft)
        );
        assert_eq!(PhysicalKey::from_code("F24"), Some(PhysicalKey::F(24)));
        assert_eq!(PhysicalKey::from_code("F36"), None);
        assert_eq!(PhysicalKey::from_code("Unknown"), None);
    }

    #[test]
    fn key_text_holds_short_text_only() {
        assert_eq!(KeyText::new("e\u{301}").unwrap().as_str(), "e\u{301}");
        assert!(KeyText::new("0123456789abcdef").is_none());
        assert_eq!(KeyText::from_char('ą').as_str(), "ą");
    }
}
