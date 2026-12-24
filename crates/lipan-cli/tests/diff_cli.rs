//! End-to-end CLI tests for `lipan diff` using real `tui-lipan.semantic/2` payloads.
use std::fs;
use std::process::Command;

use serde_json::{Value, json};

const LIPAN: &str = env!("CARGO_BIN_EXE_lipan");

fn node(role: &str, id: Option<&str>, name: Option<&str>, y: i64, children: Vec<Value>) -> Value {
    let bounds = json!({"x": 2, "y": y, "w": 40, "h": 1});
    json!({
        "automation_id": id,
        "role": role,
        "name": name,
        "description": null,
        "value": null,
        "range": null,
        "text": null,
        "table": null,
        "live": "off",
        "focused": false,
        "enabled": true,
        "read_only": false,
        "invalid": false,
        "busy": false,
        "modal": false,
        "selected": null,
        "expanded": null,
        "checked": null,
        "level": null,
        "bounds": bounds,
        "clipped_bounds": bounds,
        "in_view": true,
        "actionable": role == "button" || role == "text_box",
        "actions": if role == "button" { json!(["focus", "press"]) } else { json!([]) },
        "overlay_order": null,
        "truncated": [],
        "children": children,
    })
}

fn todo_snapshot(generation: u64, draft_focused: bool, items: &[&str]) -> Value {
    let mut children: Vec<Value> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let y = 7 + i as i64;
            let btn = node("button", None, Some(item), y, vec![]);
            node("group", None, None, y, vec![btn])
        })
        .collect();

    let mut draft = node("text_box", Some("draft"), Some("Add a task..."), 2, vec![]);
    draft["focused"] = json!(draft_focused);
    draft["value"] = json!({"text": "", "sensitivity": "public"});
    draft["actions"] = json!(["focus", "set_value"]);
    draft["text"] = json!({
        "line_count": 1,
        "first_line": 0,
        "lines": [{"text": "", "marker": null, "soft_wrapped": false, "bounds": {"x": 43, "y": 3, "w": 24, "h": 1}}],
        "caret": {"line": 0, "character": 0},
        "selection_anchor": null,
        "read_only": false,
        "multiline": false
    });
    children.push(draft);

    let mut add = node("button", Some("add"), Some("Add"), 3, vec![]);
    add["focused"] = json!(!draft_focused);
    children.push(add);

    let mut root = node("application", None, None, 0, children);
    root["bounds"] = json!({"x": 0, "y": 0, "w": 80, "h": 24});
    root["clipped_bounds"] = root["bounds"].clone();
    json!({
        "schema": "tui-lipan.semantic/2",
        "generation": generation,
        "viewport": {"x": 0, "y": 0, "w": 80, "h": 24},
        "root": root,
    })
}

#[test]
fn lipan_diff_binary_compares_real_semantic_snapshots_and_handles_flags() {
    let dir = tempfile::tempdir().unwrap();
    let before = dir.path().join("-before.json");
    let after = dir.path().join("-after.json");
    fs::write(&before, todo_snapshot(1, true, &["tea"]).to_string()).unwrap();
    fs::write(
        &after,
        todo_snapshot(2, false, &["tea", "buy milk"]).to_string(),
    )
    .unwrap();

    // Help lists diff and its flags.
    let help = Command::new(LIPAN)
        .args(["diff", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("tui-lipan.semantic/2"), "{help_text}");
    assert!(help_text.contains("--check"), "{help_text}");

    // Human output with `--` for hyphen-prefixed paths.
    let human = Command::new(LIPAN)
        .args(["diff", "--"])
        .args([&before, &after])
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(0));
    let out = String::from_utf8_lossy(&human.stdout);
    assert!(out.contains("text-box #draft"), "{out}");
    assert!(out.contains("+ button \"buy milk\""), "{out}");

    // `--json --check` exits 1 when changes exist, 0 when equal.
    let checked = Command::new(LIPAN)
        .args(["diff", "--json", "--check", "--"])
        .args([&before, &after])
        .output()
        .unwrap();
    assert_eq!(checked.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(report["version"], 1);
    assert_eq!(report["ok"], true);
    assert_eq!(report["changed"], true);
    assert_eq!(report["summary"]["added"], 1);

    let equal = Command::new(LIPAN)
        .args(["diff", "--json", "--check", "--"])
        .args([&before, &before])
        .output()
        .unwrap();
    assert_eq!(equal.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&equal.stdout).unwrap();
    assert_eq!(report["changed"], false);

    // Invalid input exits 2 with structured JSON error when `--json` is passed.
    let bogus = dir.path().join("bogus.json");
    fs::write(
        &bogus,
        r#"{"viewport":{"x":0,"y":0,"w":80,"h":24},"widgets":[]}"#,
    )
    .unwrap();
    let bad = Command::new(LIPAN)
        .args(["diff", "--json"])
        .args([&bogus, &bogus])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let err: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(err["version"], 1);
    assert_eq!(err["ok"], false);
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("TUI_LIPAN_SNAPSHOT")
    );
}
