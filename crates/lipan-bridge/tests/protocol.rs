//! Exercise the executable's pipe framing without requiring either SDK at Cargo test time.
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn exchange(messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lipan-bridge"))
        .arg("offscreen")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, r#"{{"width":20,"height":3}}"#).unwrap();
    for message in messages {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn edits_use_the_returned_view_before_the_next_keystroke() {
    let draft = |value| {
        json!({"op":"view","root":{
            "kind":"input","id":"name","label":"Name","value":value,
            "disabled":false,"masked":false,"submit":true,"placeholder":""
        }})
    };
    let messages = exchange(&[
        draft(""),
        json!({"op":"focus","id":"name"}),
        json!({"op":"type","text":"ab"}),
        draft("A"),
        draft("AB"),
        json!({"op":"key","key":"enter"}),
        json!({"op":"quit"}),
    ]);
    assert_eq!(
        messages[2],
        json!({"event":"change","id":"name","value":"a"})
    );
    assert_eq!(
        messages[3],
        json!({"event":"change","id":"name","value":"Ab"})
    );
    assert!(messages[4]["text"].as_str().unwrap().contains("AB"));
    assert_eq!(
        messages[5],
        json!({"event":"submit","id":"name","value":"AB"})
    );
    assert_eq!(messages[6], json!({"quit":true}));
}

#[test]
fn invalid_callback_reply_ends_the_session_without_reusing_old_controls() {
    let messages = exchange(&[
        json!({"op":"view","root":{"kind":"button","id":"save","label":"Save","disabled":false}}),
        json!({"op":"click","id":"save"}),
        json!({"op":"view","root":{"kind":"button","id":"bad id","label":"Save","disabled":false}}),
    ]);
    assert_eq!(messages[1], json!({"event":"press","id":"save"}));
    assert!(messages[2]["error"].is_string());
    assert_eq!(messages.len(), 3);
}

#[test]
fn rejects_ambiguous_tabs_and_unusable_slider_ranges_before_mounting() {
    let tabs = |items: &[&str]| {
        json!({
            "kind": "tabs", "id": "pages", "label": "Pages", "disabled": false,
            "items": items, "selected": "A"
        })
    };
    let slider = |min, max, value, step| {
        json!({
            "kind": "slider", "id": "gain", "label": "Gain", "disabled": false,
            "min": min, "max": max, "value": value, "step": step
        })
    };
    for root in [
        tabs(&["A", "A"]),
        tabs(&["A", " "]),
        tabs(&["B"]),
        slider(1, 0, 0, 1),
        slider(0, 10, 11, 1),
        slider(0, 10, 5, 0),
    ] {
        let messages = exchange(&[json!({"op":"view","root":root})]);
        assert!(messages[0]["error"].is_string(), "{messages:?}");
    }
}

#[test]
fn version_flag_and_mismatch_guard() {
    let output = Command::new(env!("CARGO_BIN_EXE_lipan-bridge"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("lipan-bridge {}", env!("CARGO_PKG_VERSION"))
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_lipan-bridge"))
        .arg("offscreen")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        r#"{{"width":20,"height":3,"client_version":"9.9.9"}}"#
    )
    .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let line: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        line["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("version mismatch")),
        "{line:?}"
    );
}

#[test]
fn rejects_invalid_form_control_definitions_before_mounting() {
    let textarea = |rows: u16| {
        json!({
            "kind": "textarea", "id": "notes", "label": "Notes", "value": "",
            "placeholder": "", "rows": rows, "wrap": true, "border": true,
            "read_only": false, "disabled": false
        })
    };
    let number = |min: Value, max: Value, value: Value, step: f64| {
        json!({
            "kind": "number", "id": "qty", "label": "Qty", "value": value,
            "min": min, "max": max, "step": step, "placeholder": "",
            "required": false, "disabled": false
        })
    };
    let select = |options: &[&str], selected: Option<&str>| {
        json!({
            "kind": "select", "id": "size", "label": "Size", "options": options,
            "selected": selected, "placeholder": "Pick", "disabled": false
        })
    };
    let radio = |options: &[&str], selected: Option<&str>| {
        json!({
            "kind": "radio", "id": "priority", "label": "Priority", "options": options,
            "selected": selected, "horizontal": false, "disabled": false
        })
    };
    for root in [
        textarea(0),
        textarea(257),
        number(json!(10), json!(5), json!(7), 1.0),
        number(json!(0), json!(10), json!(11), 1.0),
        number(json!(0), json!(10), json!(5), 0.0),
        select(&[], None),
        select(&["A", "A"], Some("A")),
        select(&["A", " "], None),
        select(&["A"], Some("B")),
        radio(&[], None),
        radio(&["Low", "Low"], None),
        radio(&["Low"], Some("High")),
    ] {
        let messages = exchange(&[json!({"op":"view","root":root})]);
        assert!(messages[0]["error"].is_string(), "{messages:?}");
    }
}

#[test]
fn number_input_keeps_draft_locally_and_only_commits_valid_changes() {
    let view = |value: Option<f64>| {
        json!({"op":"view","root":{
            "kind":"number","id":"qty","label":"Qty","value":value,
            "min":0.0,"max":10.0,"step":1.0,"placeholder":"",
            "required":false,"disabled":false
        }})
    };
    let messages = exchange(&[
        view(Some(2.0)),
        json!({"op":"focus","id":"qty"}),
        json!({"op":"type","text":"9"}),
        json!({"op":"key","key":"enter"}),
        json!({"op":"key","key":"escape"}),
        json!({"op":"key","key":"up"}),
        view(Some(3.0)),
        json!({"op":"close"}),
    ]);
    // Frame 0: initial (value 2, not invalid)
    assert_eq!(messages[0]["controls"][0]["role"], "spinbutton");
    assert_eq!(messages[0]["controls"][0]["value"], 2.0);
    assert_eq!(messages[0]["controls"][0]["invalid"], false);
    // Typing "9" -> draft "29" stays local, no peer event emitted
    assert!(messages[2]["controls"].is_array());
    // Pressing Enter on "29" (> max 10) marks control invalid locally without a peer event
    assert_eq!(messages[3]["controls"][0]["invalid"], true);
    assert_eq!(messages[3]["controls"][0]["value"], 2.0);
    // Escape cancels draft and clears invalid state locally
    assert_eq!(messages[4]["controls"][0]["invalid"], false);
    assert_eq!(messages[4]["controls"][0]["value"], 2.0);
    // Up steps from 2 -> 3 and sends a single committed number event
    assert_eq!(
        messages[5],
        json!({"event":"number","id":"qty","value":3.0})
    );
    assert_eq!(messages[6]["controls"][0]["value"], 3.0);
}

#[test]
fn tone_and_progress_validate_and_render_and_bundled_clients_match() {
    // Rejects text specifying both color and tone, unknown tone, or out-of-range progress.
    for root in [
        json!({"kind": "text", "value": "x", "bold": false, "color": "#ff0000", "tone": "error"}),
        json!({"kind": "text", "value": "x", "bold": false, "color": null, "tone": "neon"}),
        json!({"kind": "progress", "value": -0.1, "label": null, "tone": null}),
        json!({"kind": "progress", "value": 1.5, "label": "Over", "tone": "warning"}),
    ] {
        let messages = exchange(&[json!({"op":"view","root":root})]);
        assert!(messages[0]["error"].is_string(), "{messages:?}");
    }

    // Valid tone text + one-line progress bar render cleanly.
    let messages = exchange(&[
        json!({
            "op": "view",
            "root": {
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {"kind": "text", "value": "OK", "bold": false, "color": null, "tone": "success"},
                    {"kind": "progress", "value": 0.5, "label": "50%", "tone": "accent"}
                ]
            }
        }),
        json!({"op": "close"}),
    ]);
    let text = messages[0]["text"].as_str().unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "OK");
    assert!(
        lines[1].contains("50%"),
        "missing progress label in {text:?}"
    );
    assert!(messages[0]["ansi"].as_str().unwrap().contains("\x1b["));

    assert!(lipan_bridge::clients::NODE.contains("export async function connect("));
    assert!(lipan_bridge::clients::NODE_TYPES.contains("export function connect("));
    assert!(lipan_bridge::clients::PYTHON.contains("def connect("));
}
