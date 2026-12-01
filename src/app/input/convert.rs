use crate::core::event::{KeyEvent, KeyMods, MouseEvent, MouseKind};
use crate::host::{
    HostKey, HostKeyCode, HostModifiers, HostPointer, HostPointerKind, KeyEventKind, ModifierKey,
};

/// Tracks physical Alt reports separately from the aggregate modifier mask.
#[derive(Default)]
pub(crate) struct AltTracker {
    left: bool,
    right: bool,
}

impl AltTracker {
    pub(crate) fn update(&mut self, key: HostKey) -> crate::AltSide {
        use HostKeyCode::Modifier;
        let held = key.kind != KeyEventKind::Release;
        match key.code {
            Modifier(ModifierKey::LeftAlt) => self.left = held,
            Modifier(ModifierKey::RightAlt | ModifierKey::AltGraph) => self.right = held,
            _ if !key.modifiers.alt => {
                self.left = false;
                self.right = false;
            }
            _ => {}
        }
        match (self.left, self.right) {
            (true, false) => crate::AltSide::Left,
            (false, true) => crate::AltSide::Right,
            (true, true) => crate::AltSide::Both,
            (false, false) => crate::AltSide::Unknown,
        }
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

    pub(crate) fn observe_key(&mut self, key: HostKey) {
        use HostKeyCode::Modifier;
        match key.code {
            Modifier(ModifierKey::LeftShift | ModifierKey::RightShift) => {
                let alone = HostModifiers {
                    shift: key.modifiers.shift,
                    ..HostModifiers::NONE
                };
                self.paused = key.kind != KeyEventKind::Release && key.modifiers == alone;
            }
            _ => self.paused = false,
        }
    }

    pub(crate) fn observe_mouse(&mut self, modifiers: HostModifiers) {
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
    pub(crate) fn observe_mouse(&mut self, modifiers: HostModifiers) {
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

pub(crate) fn to_key_event(key: HostKey) -> Option<KeyEvent> {
    match (key.kind, key.code) {
        (KeyEventKind::Press | KeyEventKind::Repeat, HostKeyCode::Key(code)) => Some(KeyEvent {
            code,
            mods: key.modifiers.key_mods(),
        }),
        _ => None,
    }
}

#[cfg(feature = "terminal")]
pub(crate) fn modifier_key_state(key: HostKey) -> Option<KeyMods> {
    match key.code {
        HostKeyCode::Modifier(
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

#[cfg(feature = "terminal")]
pub(crate) fn key_modifier_state(key: HostKey) -> KeyMods {
    let mut mods = key.modifiers.key_mods();
    let active = key.kind != KeyEventKind::Release;
    match key.code {
        HostKeyCode::Modifier(ModifierKey::LeftControl | ModifierKey::RightControl) => {
            mods.ctrl = active;
        }
        HostKeyCode::Modifier(ModifierKey::LeftAlt | ModifierKey::RightAlt) => {
            mods.alt = active;
        }
        HostKeyCode::Modifier(ModifierKey::LeftShift | ModifierKey::RightShift) => {
            mods.shift = active;
        }
        HostKeyCode::Modifier(ModifierKey::LeftSuper | ModifierKey::RightSuper) => {
            mods.super_key = active;
        }
        _ => {}
    }
    mods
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
        mods: pointer.modifiers.key_mods(),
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

    use crate::core::event::{KeyCode, MouseButton};
    use crate::host::{
        HostEvent, HostKey, HostKeyCode, HostModifiers, HostPointer, HostPointerKind, KeyEventKind,
        ModifierKey,
    };

    pub(crate) fn host_event(event: Event) -> HostEvent {
        match event {
            Event::Key(event) => HostEvent::Key(key(event)),
            Event::Paste(text) => HostEvent::Paste(text),
            Event::Mouse(event) => HostEvent::Pointer(pointer(event)),
            Event::Resize(columns, rows) => HostEvent::Resize { columns, rows },
            Event::FocusGained => HostEvent::Focus(true),
            Event::FocusLost => HostEvent::Focus(false),
        }
    }

    pub(crate) fn key(event: KeyEvent) -> HostKey {
        let kind = match event.kind {
            Kind::Press => KeyEventKind::Press,
            Kind::Repeat => KeyEventKind::Repeat,
            Kind::Release => KeyEventKind::Release,
        };
        HostKey::new(key_code(event.code), kind, modifiers(event.modifiers))
    }

    fn key_code(code: Code) -> HostKeyCode {
        HostKeyCode::Key(match code {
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
            Code::Modifier(modifier) => return HostKeyCode::Modifier(modifier_key(modifier)),
            _ => return HostKeyCode::Other,
        })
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
            ModifierKeyCode::IsoLevel3Shift => ModifierKey::AltGraph,
            ModifierKeyCode::LeftHyper
            | ModifierKeyCode::RightHyper
            | ModifierKeyCode::LeftMeta
            | ModifierKeyCode::RightMeta
            | ModifierKeyCode::IsoLevel5Shift => ModifierKey::Other,
        }
    }

    pub(crate) fn modifiers(modifiers: KeyModifiers) -> HostModifiers {
        HostModifiers {
            ctrl: modifiers.contains(KeyModifiers::CONTROL),
            alt: modifiers.contains(KeyModifiers::ALT),
            shift: modifiers.contains(KeyModifiers::SHIFT),
            super_key: modifiers.contains(KeyModifiers::SUPER),
            other: modifiers.intersects(KeyModifiers::HYPER | KeyModifiers::META),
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
    use crate::host::HostEvent;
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
            alt_side: crate::AltSide::Left,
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
    fn alt_tracker_preserves_both_sides_and_releases_independently() {
        use crossterm::event::{
            KeyEvent as K, KeyEventKind as Kind, KeyModifiers as Mods, ModifierKeyCode as M,
        };
        let mut tracker = super::AltTracker::default();
        let event = |side, kind| {
            host_key(K::new_with_kind(
                CrosstermKeyCode::Modifier(side),
                Mods::ALT,
                kind,
            ))
        };
        assert_eq!(
            tracker.update(event(M::LeftAlt, Kind::Press)),
            crate::AltSide::Left
        );
        assert_eq!(
            tracker.update(host_key(K::new(CrosstermKeyCode::Char('j'), Mods::ALT))),
            crate::AltSide::Left
        );
        assert_eq!(
            tracker.update(event(M::RightAlt, Kind::Press)),
            crate::AltSide::Both
        );
        assert_eq!(
            tracker.update(event(M::LeftAlt, Kind::Release)),
            crate::AltSide::Right
        );
        assert_eq!(
            tracker.update(event(M::RightAlt, Kind::Release)),
            crate::AltSide::Unknown
        );
        tracker.update(event(M::LeftAlt, Kind::Press));
        assert_eq!(
            tracker.update(host_key(K::new(CrosstermKeyCode::Char('j'), Mods::NONE))),
            crate::AltSide::Unknown
        );
    }

    #[test]
    fn function_key_is_translated() {
        let key = CrosstermKeyEvent::new(CrosstermKeyCode::F(12), KeyModifiers::empty());
        let translated = to_key_event(host_key(key)).expect("function keys translate");
        std::assert_matches!(translated.code, KeyCode::F(12));
    }

    #[test]
    fn supported_key_is_translated() {
        let key = CrosstermKeyEvent::new(CrosstermKeyCode::Enter, KeyModifiers::empty());
        let translated = to_key_event(host_key(key)).expect("supported keys translate");
        std::assert_matches!(translated.code, KeyCode::Enter);
    }

    #[test]
    fn translates_modifiers() {
        let key = CrosstermKeyEvent::new(
            CrosstermKeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        let translated = to_key_event(host_key(key)).expect("translated");
        assert_eq!(translated.code, KeyCode::Char('c'));
        assert!(translated.mods.ctrl);
        assert!(translated.mods.shift);
        assert!(!translated.mods.alt);
        assert!(!translated.mods.super_key);
    }

    #[cfg(feature = "terminal")]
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
            modifier_key_state(host_key(press)),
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
        assert_eq!(modifier_key_state(host_key(release)), Some(KeyMods::NONE));
    }

    #[cfg(feature = "terminal")]
    #[test]
    fn every_enhanced_key_event_can_reconcile_the_modifier_mask() {
        use crossterm::event::{KeyEventKind, KeyEventState};

        let shifted_press = CrosstermKeyEvent::new_with_kind_and_state(
            CrosstermKeyCode::Char('x'),
            KeyModifiers::SHIFT,
            KeyEventKind::Press,
            KeyEventState::NONE,
        );
        assert_eq!(key_modifier_state(host_key(shifted_press)), KeyMods::SHIFT);

        let identity_lost_release = CrosstermKeyEvent::new_with_kind_and_state(
            CrosstermKeyCode::Char('\0'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
            KeyEventState::NONE,
        );
        assert_eq!(
            key_modifier_state(host_key(identity_lost_release)),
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
            let translated = to_key_event(host_key(key))
                .unwrap_or_else(|| panic!("failed to translate {:?}", ct_code));
            assert_eq!(translated.code, expected, "mismatch for {:?}", ct_code);
        }
    }

    #[test]
    fn ignores_unsupported_keys() {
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
            assert!(
                to_key_event(host_key(key)).is_none(),
                "expected {:?} to be ignored",
                code
            );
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
    ) -> HostKey {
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
        pause.observe_key(shift_key(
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
            pause.observe_key(press);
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
                HostEvent::Resize {
                    columns: 80,
                    rows: 24,
                },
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
        pause.observe_key(shift_key(
            M::RightShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT,
        ));
        assert!(pause.paused());
        pause.observe_key(host_key(KeyEvent::new(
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
        pause.observe_key(shift_key(
            M::LeftShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT,
        ));
        assert!(pause.paused());
        pause.observe_key(shift_key(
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
        pause.observe_key(shift_key(
            M::LeftShift,
            KeyEventKind::Press,
            KeyModifiers::SHIFT | KeyModifiers::ALT,
        ));
        assert!(!pause.paused());
        pause.observe_key(shift_key(
            M::LeftShift,
            KeyEventKind::Release,
            KeyModifiers::NONE,
        ));
        assert!(!pause.paused());
    }
}
