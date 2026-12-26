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
