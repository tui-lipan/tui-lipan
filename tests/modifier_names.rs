//! The chosen modifier names are process-wide, so this case has its own binary.

use std::str::FromStr;

use tui_lipan::input::{KeyBinding, KeyBindings};
use tui_lipan::{KeyMods, ModifierNames, set_modifier_names};

#[test]
fn mac_names_change_labels_but_not_identity_or_source() {
    let before = KeyBinding::from_str("ctrl-alt-super-p").unwrap();
    assert_eq!(before.label(), "Ctrl+Alt+Super+P");

    set_modifier_names(ModifierNames::Mac);

    let after = KeyBinding::from_str("control-option-cmd-p").unwrap();
    assert_eq!(after, before);
    assert_eq!(after.label(), "Ctrl+Option+Cmd+P");
    assert_eq!(after.canonical(), "Ctrl+Alt+Super+P");
    assert_eq!(after.to_source(), "ctrl-alt-super-p");
    assert_eq!(KeyMods::ALT.label(), "Option");
    assert_eq!(
        KeyBindings::from_str("alt-w, cmd-v").unwrap().to_string(),
        "Option+W / Cmd+V"
    );
}
