//! Public API contract tests for `KeyBinding`, `KeyBindings`, and `ChordMatcher`.

use std::str::FromStr;

use tui_lipan::{
    ChordMatcher, ChordResult, KeyBinding, KeyBindingParseError, KeyBindings, KeyCode, KeyEvent,
    KeyMods,
};

#[test]
fn keybinding_cases_parse_expand_match_and_round_trip() {
    use KeyCode::{BackTab, Char, Delete};
    let cases = [
        ("ctrl-minus", Char('-'), "Ctrl+-", "ctrl-minus"),
        (
            "ctrl-shift-tab",
            BackTab,
            "Ctrl+Shift+Tab",
            "ctrl-shift-tab",
        ),
        ("ctrl-del", Delete, "Ctrl+Delete", "ctrl-delete"),
        ("ctrl-ł", Char('ł'), "Ctrl+ł", "ctrl-ł"),
    ];

    for (raw, code, label, source) in cases {
        let expected = KeyEvent::new(code, KeyMods::CTRL);
        let plain = KeyEvent::new(code, KeyMods::NONE);
        let binding = KeyBinding::from_str(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(binding.key_events(), Ok(vec![expected]), "{raw}");
        assert!(binding.matches_sequence(&[expected]), "{raw}");
        assert!(!binding.matches_sequence(&[plain]), "{raw}");
        assert_eq!(KeyBinding::from_key_event(expected), binding, "{raw}");
        assert_eq!(binding.label(), label, "{raw}");
        assert_eq!(binding.to_source(), source, "{raw}");
        assert_eq!(KeyBinding::from_str(source).unwrap(), binding, "{raw}");
    }

    let ctrl_l = KeyBinding::from_str("ctrl-ł").unwrap();
    assert!(!ctrl_l.matches_sequence(&[KeyEvent::new(Char('Ł'), KeyMods::CTRL)]));
}

#[test]
fn chord_matcher_and_rejected_bindings() {
    let chord = KeyBinding::from_str("ctrl-x ctrl-del").unwrap();
    let ctrl_x = KeyEvent::new(KeyCode::Char('x'), KeyMods::CTRL);
    let ctrl_del = KeyEvent::new(KeyCode::Delete, KeyMods::CTRL);
    assert_eq!(chord.key_events(), Ok(vec![ctrl_x, ctrl_del]));
    assert_eq!(chord.to_source(), "ctrl-x ctrl-delete");

    let ctrl_x_binding = KeyBinding::from_str("ctrl-x").unwrap();
    assert_eq!(chord.prefix(1), Some(ctrl_x_binding.clone()));
    assert_eq!(chord.prefix(2), Some(chord.clone()));
    assert_eq!(chord.prefix(0), None);
    assert_eq!(chord.prefix(3), None);
    assert!(chord.starts_with(&ctrl_x_binding) && chord.starts_with(&chord));
    assert!(!ctrl_x_binding.starts_with(&chord));

    let mut matcher = ChordMatcher::new(vec![(chord, "del")]);
    assert_eq!(matcher.pending_prefix(), None);
    assert_eq!(matcher.feed(&ctrl_x), ChordResult::Pending);
    assert_eq!(matcher.pending_prefix(), Some(ctrl_x_binding));
    assert_eq!(matcher.feed(&ctrl_del), ChordResult::Matched(&"del"));
    assert_eq!(matcher.pending_prefix(), None);

    let backtab = KeyBinding::from_str("ctrl-shift-tab").unwrap();
    assert!(!backtab.matches_sequence(&[KeyEvent::new(KeyCode::Tab, KeyMods::CTRL)]));
    assert!(matches!(
        KeyBinding::from_str("ctrl-foo"),
        Err(KeyBindingParseError::Invalid(_))
    ));
    assert!(matches!(
        KeyBindings::from_str("ctrl-c, ctrl-foo"),
        Err(KeyBindingParseError::Invalid(_))
    ));
}
