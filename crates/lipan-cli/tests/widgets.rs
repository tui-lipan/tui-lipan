//! The contract tools rely on: JSON on stdout and an exit code, with no
//! terminal and outside any project.

use serde_json::Value;
use std::process::{Command, Stdio};

fn lipan(args: &[&str]) -> (bool, Value) {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_lipan"))
        .args(args)
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let json = serde_json::from_slice(&output.stdout).expect("stdout holds one JSON document");
    (output.status.success(), json)
}

#[test]
fn reports_and_failures_are_versioned_json() {
    let (ok, list) = lipan(&["widgets", "--json"]);
    assert!(ok && list["ok"] == true && list["version"] == 1);
    assert_eq!(list["tui_lipan"], env!("CARGO_PKG_VERSION"));

    let (ok, button) = lipan(&["describe", "button", "--json"]);
    assert!(ok);
    assert_eq!(button["widget"]["import"], "tui_lipan::prelude::Button");

    for args in [
        &["describe", "Buton", "--json"][..],
        &["describe", "--json"],
        &["widgets", "--nope", "--json"],
    ] {
        let (ok, failure) = lipan(args);
        assert!(!ok, "{args:?} exits with a failure");
        assert_eq!(failure["ok"], false);
        assert_eq!(failure["version"], 1);
        assert!(failure["code"].is_string() && failure["error"].is_string());
    }
}
