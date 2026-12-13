use crate::core::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyMods, KeyText, ModifierKey, ModifierSide, ModifierSides,
    MouseEvent, MouseKind, PhysicalKey,
};
use crate::host::{HostPointer, HostPointerKind};

/// Tracks which side of each modifier is held from the modifier keys a host reports, for hosts
/// that do not say which side a key's modifiers are on.
#[derive(Default)]
pub(crate) struct SideTracker {
    held: [[bool; 2]; 4],
}

impl SideTracker {
    const SHIFT: usize = 0;
    const CTRL: usize = 1;
    const ALT: usize = 2;
    const SUPER: usize = 3;

    /// The sides held once `key` happened: the host's own when it reports any, else those the
    /// modifier keys seen so far tell.
    pub(crate) fn update(&mut self, key: &KeyEvent) -> ModifierSides {
        let held = key.kind != KeyEventKind::Release;
        if let KeyCode::Modifier(modifier) = key.code
            && let Some((index, side)) = Self::slot(modifier)
        {
            self.held[index][side] = held;
        }
        for (index, down) in [
            (Self::SHIFT, key.mods.shift),
            (Self::CTRL, key.mods.ctrl),
            (Self::ALT, key.mods.alt),
            (Self::SUPER, key.mods.super_key),
        ] {
            let own_key = matches!(key.code, KeyCode::Modifier(m) if Self::slot(m).is_some_and(|(i, _)| i == index));
            if !down && !own_key {
                self.held[index] = [false; 2];
            }
        }
        if key.sides != ModifierSides::UNKNOWN {
            return key.sides;
        }
        let side = |index: usize| ModifierSide::from_held(self.held[index][0], self.held[index][1]);
        ModifierSides {
            shift: side(Self::SHIFT),
            ctrl: side(Self::CTRL),
            alt: side(Self::ALT),
            super_key: side(Self::SUPER),
        }
    }

    fn slot(modifier: ModifierKey) -> Option<(usize, usize)> {
        Some(match modifier {
            ModifierKey::LeftShift => (Self::SHIFT, 0),
            ModifierKey::RightShift => (Self::SHIFT, 1),
            ModifierKey::LeftControl => (Self::CTRL, 0),
            ModifierKey::RightControl => (Self::CTRL, 1),
            ModifierKey::LeftAlt => (Self::ALT, 0),
            ModifierKey::RightAlt | ModifierKey::AltGraph => (Self::ALT, 1),
            ModifierKey::LeftSuper => (Self::SUPER, 0),
            ModifierKey::RightSuper => (Self::SUPER, 1),
            _ => return None,
        })
    }
}

/// Pauses modifier-key reporting from a lone Shift press until Shift is known to be released.
///
/// Host terminals select text with Shift+drag while the app captures the mouse. With every key
/// reported, the Shift release becomes a key report, and a host may treat it as typing and clear
/// that selection. Ghostty does under XKB `shift:both_capslock_cancel`, where the release
/// resolves to `Caps_Lock`. Without all-keys reporting a modifier release sends nothing. The next
/// key, or a mouse event without Shift, resumes reporting.
#[derive(Default)]
pub(crate) struct ShiftPause {
    paused: bool,
}

impl ShiftPause {
    pub(crate) fn paused(&self) -> bool {
        self.paused
    }

    pub(crate) fn reset(&mut self) {
        self.paused = false;
    }

    pub(crate) fn observe_key(&mut self, key: &KeyEvent) {
        match key.code {
            KeyCode::Modifier(ModifierKey::LeftShift | ModifierKey::RightShift) => {
                let alone = KeyMods {
                    shift: key.mods.shift,
                    ..KeyMods::NONE
                };
                self.paused = key.kind != KeyEventKind::Release && key.mods == alone;
            }
            _ => self.paused = false,
        }
    }

    pub(crate) fn observe_mouse(&mut self, modifiers: KeyMods) {
        if !modifiers.shift {
            self.paused = false;
        }
    }
}

/// Ctrl and Shift as the latest mouse report saw them.
///
/// Without all-keys reporting a modifier press sends nothing, so a key held before reporting is
/// enabled would stay unknown until it is released and pressed again. Every mouse report carries
/// the modifier mask, so the report that led the app to enable reporting supplies the starting
/// set, and later reports correct a press or release the keyboard never sent.
#[derive(Default)]
pub(crate) struct PointerModifiers {
    latest: Option<KeyMods>,
}

impl PointerModifiers {
    pub(crate) fn observe_mouse(&mut self, modifiers: KeyMods) {
        self.latest = Some(KeyMods {
            ctrl: modifiers.ctrl,
            shift: modifiers.shift,
            ..KeyMods::NONE
        });
    }

    /// A key event is newer than any mouse report, and its modifiers may since have been released.
    pub(crate) fn forget(&mut self) {
        self.latest = None;
    }

    /// The held set when reporting turns on.
    pub(crate) fn initial(&self) -> KeyMods {
        self.latest.unwrap_or(KeyMods::NONE)
    }

    /// `held` with Ctrl and Shift taken from the latest mouse report.
    pub(crate) fn reconcile(&self, held: KeyMods) -> KeyMods {
        match self.latest {
            Some(latest) => KeyMods {
                ctrl: latest.ctrl,
                shift: latest.shift,
                ..held
            },
            None => held,
        }
    }
}

#[cfg(feature = "terminal-core")]
pub(crate) fn modifier_key_state(key: &KeyEvent) -> Option<KeyMods> {
    match key.code {
        KeyCode::Modifier(
            ModifierKey::LeftControl
            | ModifierKey::RightControl
            | ModifierKey::LeftAlt
            | ModifierKey::RightAlt
            | ModifierKey::LeftShift
            | ModifierKey::RightShift
            | ModifierKey::LeftSuper
            | ModifierKey::RightSuper,
        ) => Some(key_modifier_state(key)),
        _ => None,
    }
}

#[cfg(feature = "terminal-core")]
pub(crate) fn key_modifier_state(key: &KeyEvent) -> KeyMods {
    let mut mods = key.mods;
    let active = key.kind != KeyEventKind::Release;
    match key.code {
        KeyCode::Modifier(ModifierKey::LeftControl | ModifierKey::RightControl) => {
            mods.ctrl = active;
        }
        KeyCode::Modifier(ModifierKey::LeftAlt | ModifierKey::RightAlt) => {
            mods.alt = active;
        }
        KeyCode::Modifier(ModifierKey::LeftShift | ModifierKey::RightShift) => {
            mods.shift = active;
        }
        KeyCode::Modifier(ModifierKey::LeftSuper | ModifierKey::RightSuper) => {
            mods.super_key = active;
        }
        _ => {}
    }
    mods
}

/// Where a key a terminal reported as from the keypad is.
pub(crate) fn keypad_key(code: KeyCode) -> Option<PhysicalKey> {
    use PhysicalKey as P;
    Some(match code {
        KeyCode::Char('0') | KeyCode::Insert => P::Numpad0,
        KeyCode::Char('1') | KeyCode::End => P::Numpad1,
        KeyCode::Char('2') | KeyCode::Down => P::Numpad2,
        KeyCode::Char('3') | KeyCode::PageDown => P::Numpad3,
        KeyCode::Char('4') | KeyCode::Left => P::Numpad4,
        KeyCode::Char('5') | KeyCode::Unidentified => P::Numpad5,
        KeyCode::Char('6') | KeyCode::Right => P::Numpad6,
        KeyCode::Char('7') | KeyCode::Home => P::Numpad7,
        KeyCode::Char('8') | KeyCode::Up => P::Numpad8,
        KeyCode::Char('9') | KeyCode::PageUp => P::Numpad9,
        KeyCode::Char('.') | KeyCode::Delete => P::NumpadDecimal,
        KeyCode::Char('/') => P::NumpadDivide,
        KeyCode::Char('*') => P::NumpadMultiply,
        KeyCode::Char('-') => P::NumpadSubtract,
        KeyCode::Char('+') => P::NumpadAdd,
        KeyCode::Char('=') => P::NumpadEqual,
        KeyCode::Char(',') => P::NumpadComma,
        KeyCode::Enter => P::NumpadEnter,
        _ => return None,
    })
}

/// The text a terminal's key report typed. A terminal sends text for character keys only, and
/// none with Ctrl, Alt or Super.
pub(crate) fn reported_text(code: KeyCode, kind: KeyEventKind, mods: KeyMods) -> KeyText {
    match code {
        KeyCode::Char(ch)
            if kind != KeyEventKind::Release && !mods.ctrl && !mods.alt && !mods.super_key =>
        {
            KeyText::from_char(ch)
        }
        _ => KeyText::EMPTY,
    }
}

/// The mouse event an app sees. It is not told of a horizontal wheel.
pub(crate) fn to_mouse_event(pointer: HostPointer) -> Option<MouseEvent> {
    let kind = match pointer.kind {
        HostPointerKind::Down(button) => MouseKind::Down(button),
        HostPointerKind::Up(button) => MouseKind::Up(button),
        HostPointerKind::Drag(button) => MouseKind::Drag(button),
        HostPointerKind::Moved => MouseKind::Moved,
        HostPointerKind::ScrollDown => MouseKind::ScrollDown,
        HostPointerKind::ScrollUp => MouseKind::ScrollUp,
        HostPointerKind::ScrollLeft | HostPointerKind::ScrollRight => return None,
    };

    Some(MouseEvent {
        x: pointer.column,
        y: pointer.row,
        kind,
        mods: pointer.modifiers,
    })
}

pub(crate) fn translate_mouse_to_viewport(
    event: MouseEvent,
    origin_x: u16,
    origin_y: u16,
    width: u16,
    height: u16,
) -> Option<MouseEvent> {
    if width == 0 || height == 0 {
        return None;
    }

    let max_x = origin_x.saturating_add(width);
    let max_y = origin_y.saturating_add(height);
    if event.x < origin_x || event.x >= max_x || event.y < origin_y || event.y >= max_y {
        return None;
    }

    Some(MouseEvent {
        x: event.x.saturating_sub(origin_x),
        y: event.y.saturating_sub(origin_y),
        ..event
    })
}

/// crossterm's events, which Windows console input is read as.
#[cfg(any(test, not(any(unix, target_arch = "wasm32"))))]
pub(crate) mod crossterm_events {
    use crossterm::event::{
        Event, KeyCode as Code, KeyEvent, KeyEventKind as Kind, KeyModifiers, ModifierKeyCode,
        MouseButton as Button, MouseEvent, MouseEventKind,
    };

    use crossterm::event::{KeyEventState, MediaKeyCode};

    use crate::core::event::{
        KeyCode, KeyEvent as LipanKey, KeyEventKind, KeyLocks, KeyMods, MediaKey, ModifierKey,
        MouseButton,
    };
    use crate::host::{HostEvent, HostPointer, HostPointerKind, HostSize};

    pub(crate) fn host_event(event: Event) -> HostEvent {
        match event {
            Event::Key(event) => HostEvent::Key(key(event)),
            Event::Paste(text) => HostEvent::Paste(text),
            Event::Mouse(event) => HostEvent::Pointer(pointer(event)),
            Event::Resize(columns, rows) => HostEvent::Resize(HostSize::new(columns, rows)),
            Event::FocusGained => HostEvent::Focus(true),
            Event::FocusLost => HostEvent::Focus(false),
        }
    }

    /// A terminal's key report. A terminal tells neither where the key is, except on the keypad,
    /// nor which side a modifier is on, except by reporting the modifier keys themselves.
    pub(crate) fn key(event: KeyEvent) -> LipanKey {
        let kind = match event.kind {
            Kind::Press => KeyEventKind::Press,
            Kind::Repeat => KeyEventKind::Repeat,
            Kind::Release => KeyEventKind::Release,
        };
        let mods = modifiers(event.modifiers);
        let code = key_code(event.code);
        let keypad = event.state.contains(KeyEventState::KEYPAD);
        LipanKey::new(code, mods)
            .with_kind(kind)
            .with_physical(keypad.then(|| super::keypad_key(code)).flatten())
            .with_text(super::reported_text(code, kind, mods))
            .with_locks(KeyLocks {
                caps_lock: event.state.contains(KeyEventState::CAPS_LOCK),
                num_lock: event.state.contains(KeyEventState::NUM_LOCK),
            })
    }

    fn key_code(code: Code) -> KeyCode {
        match code {
            Code::Char(c) => KeyCode::Char(c),
            Code::F(n) => KeyCode::F(n),
            Code::Insert => KeyCode::Insert,
            Code::Enter => KeyCode::Enter,
            Code::Esc => KeyCode::Esc,
            Code::BackTab => KeyCode::BackTab,
            Code::Tab => KeyCode::Tab,
            Code::Backspace => KeyCode::Backspace,
            Code::Delete => KeyCode::Delete,
            Code::Home => KeyCode::Home,
            Code::End => KeyCode::End,
            Code::PageUp => KeyCode::PageUp,
            Code::PageDown => KeyCode::PageDown,
            Code::Up => KeyCode::Up,
            Code::Down => KeyCode::Down,
            Code::Left => KeyCode::Left,
            Code::Right => KeyCode::Right,
            Code::CapsLock => KeyCode::CapsLock,
            Code::ScrollLock => KeyCode::ScrollLock,
            Code::NumLock => KeyCode::NumLock,
            Code::PrintScreen => KeyCode::PrintScreen,
            Code::Pause => KeyCode::Pause,
            Code::Menu => KeyCode::Menu,
            Code::Media(media) => KeyCode::Media(media_key(media)),
            Code::Modifier(modifier) => KeyCode::Modifier(modifier_key(modifier)),
            Code::KeypadBegin | Code::Null => KeyCode::Unidentified,
        }
    }

    fn media_key(media: MediaKeyCode) -> MediaKey {
        match media {
            MediaKeyCode::Play => MediaKey::Play,
            MediaKeyCode::Pause => MediaKey::Pause,
            MediaKeyCode::PlayPause => MediaKey::PlayPause,
            MediaKeyCode::Reverse => MediaKey::Reverse,
            MediaKeyCode::Stop => MediaKey::Stop,
            MediaKeyCode::FastForward => MediaKey::FastForward,
            MediaKeyCode::Rewind => MediaKey::Rewind,
            MediaKeyCode::TrackNext => MediaKey::TrackNext,
            MediaKeyCode::TrackPrevious => MediaKey::TrackPrevious,
            MediaKeyCode::Record => MediaKey::Record,
            MediaKeyCode::LowerVolume => MediaKey::LowerVolume,
            MediaKeyCode::RaiseVolume => MediaKey::RaiseVolume,
            MediaKeyCode::MuteVolume => MediaKey::MuteVolume,
        }
    }

    fn modifier_key(modifier: ModifierKeyCode) -> ModifierKey {
        match modifier {
            ModifierKeyCode::LeftShift => ModifierKey::LeftShift,
            ModifierKeyCode::RightShift => ModifierKey::RightShift,
            ModifierKeyCode::LeftControl => ModifierKey::LeftControl,
            ModifierKeyCode::RightControl => ModifierKey::RightControl,
            ModifierKeyCode::LeftAlt => ModifierKey::LeftAlt,
            ModifierKeyCode::RightAlt => ModifierKey::RightAlt,
            ModifierKeyCode::LeftSuper => ModifierKey::LeftSuper,
            ModifierKeyCode::RightSuper => ModifierKey::RightSuper,
            ModifierKeyCode::LeftHyper => ModifierKey::LeftHyper,
            ModifierKeyCode::RightHyper => ModifierKey::RightHyper,
            ModifierKeyCode::LeftMeta => ModifierKey::LeftMeta,
            ModifierKeyCode::RightMeta => ModifierKey::RightMeta,
            ModifierKeyCode::IsoLevel3Shift => ModifierKey::AltGraph,
            ModifierKeyCode::IsoLevel5Shift => ModifierKey::IsoLevel5Shift,
        }
    }

    pub(crate) fn modifiers(modifiers: KeyModifiers) -> KeyMods {
        KeyMods {
            ctrl: modifiers.contains(KeyModifiers::CONTROL),
            alt: modifiers.contains(KeyModifiers::ALT),
            shift: modifiers.contains(KeyModifiers::SHIFT),
            super_key: modifiers.contains(KeyModifiers::SUPER),
            hyper: modifiers.contains(KeyModifiers::HYPER),
            meta: modifiers.contains(KeyModifiers::META),
        }
    }

    pub(crate) fn pointer(event: MouseEvent) -> HostPointer {
        let button = |button| match button {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
        };
        let kind = match event.kind {
            MouseEventKind::Down(pressed) => HostPointerKind::Down(button(pressed)),
            MouseEventKind::Up(released) => HostPointerKind::Up(button(released)),
            MouseEventKind::Drag(held) => HostPointerKind::Drag(button(held)),
            MouseEventKind::Moved => HostPointerKind::Moved,
            MouseEventKind::ScrollDown => HostPointerKind::ScrollDown,
            MouseEventKind::ScrollUp => HostPointerKind::ScrollUp,
            MouseEventKind::ScrollLeft => HostPointerKind::ScrollLeft,
            MouseEventKind::ScrollRight => HostPointerKind::ScrollRight,
        };
        HostPointer {
            modifiers: modifiers(event.modifiers),
            ..HostPointer::new(kind, event.column, event.row)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::crossterm_events::{key as host_key, modifiers as host_modifiers};
    use super::*;
    use crate::core::event::{KeyCode, MouseButton};
    use crate::host::{HostEvent, HostSize};
    use crossterm::event::{
        KeyCode as CrosstermKeyCode, KeyEvent as CrosstermKeyEvent, KeyModifiers,
    };

    #[test]
    fn pointer_modifiers_supply_ctrl_held_before_reporting_until_a_key_arrives() {
        let mut pointer = super::PointerModifiers::default();
        pointer.observe_mouse(host_modifiers(KeyModifiers::CONTROL));
        assert!(pointer.initial().ctrl);

        let held = KeyMods {
            ctrl: true,
            alt: true,
            ..KeyMods::NONE
        };
        pointer.observe_mouse(host_modifiers(KeyModifiers::ALT));
        assert_eq!(
            pointer.reconcile(held),
            KeyMods {
                ctrl: false,
                ..held
            },
            "a mouse report corrects Ctrl and keeps what only the keyboard knows"
        );

        pointer.observe_mouse(host_modifiers(KeyModifiers::CONTROL));
        pointer.forget();
        assert_eq!(pointer.initial(), KeyMods::NONE);
        assert_eq!(pointer.reconcile(held), held);
    }

    #[test]
    fn side_tracker_follows_modifier_keys_and_prefers_the_hosts_sides() {
        use crossterm::event::{
            KeyEvent as K, KeyEventKind as Kind, KeyModifiers as Mods, ModifierKeyCode as M,
        };
        let mut tracker = super::SideTracker::default();
        let event = |side, kind| {
            host_key(K::new_with_kind(
                CrosstermKeyCode::Modifier(side),
                Mods::ALT,
                kind,
            ))
        };
        let alt = |sides: ModifierSides| sides.alt;
        assert_eq!(
            alt(tracker.update(&event(M::LeftAlt, Kind::Press))),
            ModifierSide::Left
        );
        assert_eq!(
            alt(tracker.update(&host_key(K::new(CrosstermKeyCode::Char('j'), Mods::ALT)))),
            ModifierSide::Left
        );
        assert_eq!(
            alt(tracker.update(&event(M::RightAlt, Kind::Press))),
            ModifierSide::Both
        );
        assert_eq!(
            alt(tracker.update(&event(M::LeftAlt, Kind::Release))),
            ModifierSide::Right
        );
        assert_eq!(
            alt(tracker.update(&event(M::RightAlt, Kind::Release))),
            ModifierSide::Unknown
        );
        tracker.update(&event(M::LeftAlt, Kind::Press));
        assert_eq!(
            alt(tracker.update(&host_key(K::new(CrosstermKeyCode::Char('j'), Mods::NONE)))),
            ModifierSide::Unknown
        );

        let told = ModifierSides {
            ctrl: ModifierSide::Right,
            ..ModifierSides::UNKNOWN
        };
        let key = KeyEvent::new(KeyCode::Char('a'), KeyMods::CTRL).with_sides(told);
        assert_eq!(tracker.update(&key), told);
    }

    #[test]
    fn function_key_is_translated() {
        let key = CrosstermKeyEvent::new(CrosstermKeyCode::F(12), KeyModifiers::empty());
        let translated = host_key(key);
        std::assert_matches!(translated.code, KeyCode::F(12));
    }

    #[test]
    fn supported_key_is_translated() {
        let key = CrosstermKeyEvent::new(CrosstermKeyCode::Enter, KeyModifiers::empty());
        let translated = host_key(key);
        std::assert_matches!(translated.code, KeyCode::Enter);
    }

    #[test]
    fn translates_modifiers() {
        let key = CrosstermKeyEvent::new(
            CrosstermKeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        let translated = host_key(key);
        assert_eq!(translated.code, KeyCode::Char('c'));
        assert!(translated.mods.ctrl);
        assert!(translated.mods.shift);
        assert!(!translated.mods.alt);
        assert!(!translated.mods.super_key);
    }

    #[cfg(feature = "terminal-core")]
    #[test]
    fn modifier_key_events_report_the_effective_held_state() {
        use crossterm::event::{KeyEventKind, KeyEventState, ModifierKeyCode};

        let press = CrosstermKeyEvent::new_with_kind_and_state(
            CrosstermKeyCode::Modifier(ModifierKeyCode::LeftControl),
            KeyModifiers::SHIFT,
            KeyEventKind::Press,
            KeyEventState::NONE,
        );
        assert_eq!(
            modifier_key_state(&host_key(press)),
            Some(KeyMods {
                ctrl: true,
                shift: true,
                ..KeyMods::NONE
            })
        );

        let release = CrosstermKeyEvent::new_with_kind_and_state(
            CrosstermKeyCode::Modifier(ModifierKeyCode::LeftControl),
            // Crossterm includes the modifier represented by `KeyCode::Modifier` even on release.
            KeyModifiers::CONTROL,
            KeyEventKind::Release,
            KeyEventState::NONE,
        );
        assert_eq!(modifier_key_state(&host_key(release)), Some(KeyMods::NONE));
    }

    #[cfg(feature = "terminal-core")]
    #[test]
    fn every_enhanced_key_event_can_reconcile_the_modifier_mask() {
        use crossterm::event::{KeyEventKind, KeyEventState};

        let shifted_press = CrosstermKeyEvent::new_with_kind_and_state(
            CrosstermKeyCode::Char('x'),
            KeyModifiers::SHIFT,
            KeyEventKind::Press,
            KeyEventState::NONE,
        );
        assert_eq!(key_modifier_state(&host_key(shifted_press)), KeyMods::SHIFT);

        let identity_lost_release = CrosstermKeyEvent::new_with_kind_and_state(
            CrosstermKeyCode::Char('\0'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
            KeyEventState::NONE,
        );
        assert_eq!(
            key_modifier_state(&host_key(identity_lost_release)),
            KeyMods::NONE
        );
    }

    #[test]
    fn translates_all_supported_keys() {
        let cases = [
            (CrosstermKeyCode::Left, KeyCode::Left),
            (CrosstermKeyCode::Right, KeyCode::Right),
            (CrosstermKeyCode::Up, KeyCode::Up),
            (CrosstermKeyCode::Down, KeyCode::Down),
            (CrosstermKeyCode::Home, KeyCode::Home),
            (CrosstermKeyCode::End, KeyCode::End),
            (CrosstermKeyCode::PageUp, KeyCode::PageUp),
            (CrosstermKeyCode::PageDown, KeyCode::PageDown),
            (CrosstermKeyCode::Enter, KeyCode::Enter),
            (CrosstermKeyCode::Esc, KeyCode::Esc),
            (CrosstermKeyCode::Tab, KeyCode::Tab),
            (CrosstermKeyCode::Backspace, KeyCode::Backspace),
            (CrosstermKeyCode::Delete, KeyCode::Delete),
            (CrosstermKeyCode::Insert, KeyCode::Insert),
            (CrosstermKeyCode::F(12), KeyCode::F(12)),
            (CrosstermKeyCode::Char('a'), KeyCode::Char('a')),
        ];

        for (ct_code, expected) in cases {
            let key = CrosstermKeyEvent::new(ct_code, KeyModifiers::empty());
            let translated = host_key(key);
            assert_eq!(translated.code, expected, "mismatch for {:?}", ct_code);
        }
    }

    #[test]
    fn keys_apps_are_not_told_of_reach_only_who_asks() {
        let unsupported = [
            CrosstermKeyCode::Null,
            CrosstermKeyCode::CapsLock,
            CrosstermKeyCode::ScrollLock,
            CrosstermKeyCode::NumLock,
            CrosstermKeyCode::PrintScreen,
            CrosstermKeyCode::Pause,
            CrosstermKeyCode::Menu,
            CrosstermKeyCode::KeypadBegin,
        ];

        for code in unsupported {
            let key = CrosstermKeyEvent::new(code, KeyModifiers::empty());
            assert!(!host_key(key).is_dispatched(), "{code:?}");
        }
    }

    #[test]
    fn mouse_translation_maps_to_viewport_local_coords() {
        let event = MouseEvent {
            x: 8,
            y: 13,
            kind: MouseKind::Moved,
            mods: KeyMods::default(),
        };

        let translated = translate_mouse_to_viewport(event, 2, 10, 20, 5)
            .expect("event inside viewport should translate");

        assert_eq!(translated.x, 6);
        assert_eq!(translated.y, 3);
        assert_eq!(translated.kind, MouseKind::Moved);
    }

    #[test]
    fn mouse_translation_drops_out_of_bounds_events() {
        let event = MouseEvent {
            x: 8,
            y: 16,
            kind: MouseKind::Down(MouseButton::Left),
            mods: KeyMods::default(),
        };

        let translated = translate_mouse_to_viewport(event, 2, 10, 20, 5);
        assert!(translated.is_none());
    }

    fn shift_key(
        code: crossterm::event::ModifierKeyCode,
        kind: crossterm::event::KeyEventKind,
        modifiers: crossterm::event::KeyModifiers,
    ) -> crate::core::event::KeyEvent {
        host_key(crossterm::event::KeyEvent::new_with_kind(
            crossterm::event::KeyCode::Modifier(code),
            modifiers,
            kind,
        ))
    }

    #[test]
    fn a_lone_shift_press_pauses_until_a_mouse_event_without_shift() {
        use crossterm::event::{KeyEventKind, KeyModifiers, ModifierKeyCode as M};
        let mut pause = ShiftPause::default();
        pause.observe_key(&shift_key(
            M::LeftShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT,
        ));
        assert!(pause.paused());

        // Motion while Shift is still held keeps the host's release silent.
        pause.observe_mouse(host_modifiers(KeyModifiers::SHIFT));
        assert!(pause.paused());
        pause.observe_mouse(host_modifiers(KeyModifiers::NONE));
        assert!(!pause.paused());
    }

    #[test]
    fn shift_with_another_modifier_held_does_not_pause() {
        use crossterm::event::{KeyEventKind, KeyModifiers, ModifierKeyCode as M};
        for held in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
            KeyModifiers::HYPER,
            KeyModifiers::META,
        ] {
            let mut pause = ShiftPause::default();
            let press = shift_key(
                M::LeftShift,
                KeyEventKind::Press,
                KeyModifiers::SHIFT | held,
            );
            pause.observe_key(&press);
            assert!(!pause.paused(), "{held:?}");
        }
    }

    #[test]
    fn console_events_reach_the_app() {
        use crossterm::event::{Event, MouseButton as Button, MouseEvent, MouseEventKind};
        let pressed = MouseEvent {
            kind: MouseEventKind::Down(Button::Middle),
            column: 3,
            row: 4,
            modifiers: KeyModifiers::ALT,
        };
        let pointer = HostPointer {
            modifiers: host_modifiers(KeyModifiers::ALT),
            ..HostPointer::new(HostPointerKind::Down(MouseButton::Middle), 3, 4)
        };
        let enter = CrosstermKeyEvent::new(CrosstermKeyCode::Enter, KeyModifiers::NONE);
        for (event, expected) in [
            (Event::Key(enter), HostEvent::Key(host_key(enter))),
            (Event::Mouse(pressed), HostEvent::Pointer(pointer)),
            (Event::Paste("a".into()), HostEvent::Paste("a".into())),
            (
                Event::Resize(80, 24),
                HostEvent::Resize(HostSize::new(80, 24)),
            ),
            (Event::FocusGained, HostEvent::Focus(true)),
            (Event::FocusLost, HostEvent::Focus(false)),
        ] {
            assert_eq!(super::crossterm_events::host_event(event), expected);
        }
    }

    #[test]
    fn any_other_key_resumes_reporting() {
        use crossterm::event::{
            KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode as M,
        };
        let mut pause = ShiftPause::default();
        pause.observe_key(&shift_key(
            M::RightShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT,
        ));
        assert!(pause.paused());
        pause.observe_key(&host_key(KeyEvent::new(
            KeyCode::Char('A'),
            KeyModifiers::SHIFT,
        )));
        assert!(!pause.paused());
    }

    #[test]
    fn a_reported_shift_release_ends_the_pause() {
        // The release can be queued before the runner leaves all-keys reporting.
        use crossterm::event::{KeyEventKind, KeyModifiers, ModifierKeyCode as M};
        let mut pause = ShiftPause::default();
        pause.observe_key(&shift_key(
            M::LeftShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT,
        ));
        assert!(pause.paused());
        pause.observe_key(&shift_key(
            M::LeftShift,
            KeyEventKind::Release,
            KeyModifiers::SHIFT,
        ));
        assert!(!pause.paused());
    }

    #[test]
    fn shift_with_other_modifiers_or_a_release_does_not_pause() {
        use crossterm::event::{KeyEventKind, KeyModifiers, ModifierKeyCode as M};
        let mut pause = ShiftPause::default();
        pause.observe_key(&shift_key(
            M::LeftShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT | KeyModifiers::ALT,
        ));
        assert!(!pause.paused());
        pause.observe_key(&shift_key(
            M::LeftShift,
            KeyEventKind::Release,
            KeyModifiers::NONE,
        ));
        assert!(!pause.paused());
    }
}
