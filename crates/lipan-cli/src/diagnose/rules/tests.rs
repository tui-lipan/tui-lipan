//! Geometry in these trees comes from snapshots of real apps.

use serde_json::{Value, json};

use super::analyze;

type Cells = (i64, i64, u64, u64);

fn rect((x, y, w, h): Cells) -> Value {
    json!({"x": x, "y": y, "w": w, "h": h})
}

fn node(role: &str, name: Option<&str>, bounds: Cells) -> Value {
    let actions = match role {
        "button" | "text_box" | "checkbox" | "combo_box" => json!(["click", "focus"]),
        "list" | "text_area" => json!(["click", "focus", "scroll"]),
        "scroll_view" => json!(["click", "scroll"]),
        _ => json!([]),
    };
    json!({
        "automation_id": null, "role": role, "name": name, "description": null, "value": null,
        "text": null, "focused": false, "enabled": true, "modal": false,
        "bounds": rect(bounds), "clipped_bounds": rect(bounds),
        "in_view": bounds.2 > 0 && bounds.3 > 0, "actions": actions,
        "overlay_order": null, "truncated": [], "children": [],
    })
}

fn button(name: &str, bounds: Cells) -> Value {
    node("button", Some(name), bounds)
}

fn group(bounds: Cells, children: Vec<Value>) -> Value {
    with(node("group", None, bounds), "children", json!(children))
}

fn with(mut node: Value, key: &str, value: Value) -> Value {
    node[key] = value;
    node
}

fn id(node: Value, id: &str) -> Value {
    with(node, "automation_id", json!(id))
}

fn clip(node: Value, visible: Cells) -> Value {
    with(node, "clipped_bounds", rect(visible))
}

/// Put a subtree on an overlay layer, as the framework does.
fn layer(mut node: Value, order: u64) -> Value {
    node["overlay_order"] = json!(order);
    for child in node["children"].as_array_mut().unwrap() {
        *child = layer(child.take(), order);
    }
    node
}

fn modal(bounds: Cells, children: Vec<Value>) -> Value {
    let dialog = with(
        node("dialog", Some("Confirm"), bounds),
        "modal",
        json!(true),
    );
    layer(with(dialog, "children", json!(children)), 0)
}

fn check(children: Vec<Value>) -> Vec<Value> {
    let root = with(
        node("application", None, (0, 0, 40, 12)),
        "children",
        json!(children),
    );
    analyze(&json!({
        "schema": "tui-lipan.semantic/2",
        "generation": 1,
        "viewport": rect((0, 0, 40, 12)),
        "root": root,
    }))
}

/// Each finding as `severity code id-or-name`.
fn summary(findings: &[Value]) -> Vec<String> {
    findings
        .iter()
        .map(|f| {
            let target = f["id"].as_str().or(f["name"].as_str()).unwrap_or("-");
            format!(
                "{} {} {target}",
                f["severity"].as_str().unwrap(),
                f["code"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn controls_squeezed_to_nothing_are_grouped_by_container() {
    let mut rows: Vec<_> = (0..4)
        .map(|i| button(&format!("Row {i}"), (0, 0, 9, 0)))
        .collect();
    rows.push(button("Row 4", (0, 0, 9, 1)));
    rows.push(with(button("Off", (0, 0, 9, 0)), "enabled", json!(false)));
    let findings = check(vec![id(group((0, 0, 40, 12), rows), "form")]);
    assert_eq!(summary(&findings), ["error hidden_control Row 0"]);
    assert_eq!(findings[0]["count"], 4);
    assert_eq!(findings[0]["container"]["id"], "form");

    // The whole pane is gone, which an app can do on purpose.
    let pane = group((0, 0, 0, 12), vec![button("Files", (0, 0, 0, 1))]);
    let findings = check(vec![group((0, 0, 40, 12), vec![pane])]);
    assert_eq!(summary(&findings), ["warning hidden_control Files"]);

    // An empty list takes no rows, and a tab bar scrolls to what it leaves out.
    let tabs = with(
        node("tab_list", None, (0, 0, 40, 1)),
        "children",
        json!([button("New tab", (40, 0, 0, 1))]),
    );
    assert!(check(vec![tabs, node("list", None, (0, 3, 40, 0))]).is_empty());
}

#[test]
fn hidden_text_is_one_finding_and_yields_to_hidden_controls() {
    let label = |name| node("text", Some(name), (2, 5, 8, 0));
    let card = |children| group((2, 5, 10, 1), children);
    let findings = check(vec![
        card(vec![
            node("heading", Some("private"), (2, 5, 8, 0)),
            label("  "),
        ]),
        card(vec![label("two")]),
    ]);
    assert_eq!(summary(&findings), ["warning hidden_text -"]);
    assert_eq!(findings[0]["count"], 2);

    let findings = check(vec![card(vec![
        label("User"),
        node("text_box", Some("Name"), (2, 5, 8, 0)),
    ])]);
    assert_eq!(summary(&findings), ["error hidden_control Name"]);
}

#[test]
fn only_unintended_clipping_is_reported() {
    // Below the fold of a scroll view, partly and entirely.
    let scrolled = with(
        node("scroll_view", None, (0, 0, 40, 6)),
        "children",
        json!([group(
            (0, 0, 40, 9),
            vec![
                clip(node("text_box", Some("Code"), (0, 4, 26, 3)), (0, 4, 26, 2)),
                clip(button("Reserve", (0, 8, 11, 1)), (0, 8, 11, 0)),
            ]
        )]),
    );
    // Rows past the end of a list.
    let row = with(
        node("list_item", Some("Item"), (0, 8, 40, 1)),
        "actions",
        json!(["click", "scroll"]),
    );
    let list = with(
        node("list", None, (0, 6, 40, 2)),
        "children",
        json!([clip(row, (0, 8, 40, 0))]),
    );
    assert!(check(vec![scrolled, list]).is_empty());

    // A box inside the scroll view cuts its button at any scroll position.
    let boxed = id(
        group(
            (0, 0, 12, 1),
            vec![clip(button("Send", (4, 0, 20, 1)), (4, 0, 8, 1))],
        ),
        "box",
    );
    let view = with(
        node("scroll_view", None, (0, 0, 40, 6)),
        "children",
        json!([boxed]),
    );
    let findings = check(vec![view]);
    assert_eq!(summary(&findings), ["warning clipped_control Send"]);
    assert_eq!(findings[0]["container"]["id"], "box");

    // A floating window over the edge of the screen, and one entirely outside.
    let findings = check(vec![
        clip(
            node("text_box", Some("Chat"), (30, 5, 36, 1)),
            (30, 5, 10, 1),
        ),
        clip(button("Lost", (50, 5, 8, 1)), (50, 5, 0, 1)),
    ]);
    assert_eq!(
        summary(&findings),
        ["error hidden_control Lost", "warning clipped_control Chat"]
    );
    assert_eq!(findings[1]["container"], Value::Null);
}

#[test]
fn a_button_narrower_than_its_name_is_reported() {
    // A flexible sibling took the row. Bounds and visible bounds agree.
    let findings = check(vec![group(
        (0, 4, 35, 3),
        vec![
            id(button("Cancel", (0, 5, 34, 1)), "cancel"),
            id(button("Save", (34, 5, 1, 1)), "save"),
        ],
    )]);
    assert_eq!(summary(&findings), ["warning name_does_not_fit save"]);
    assert_eq!(findings[0]["name_width"], 4);

    let wide = check(vec![button("保存設定", (0, 0, 7, 1))]);
    assert_eq!(summary(&wide), ["warning name_does_not_fit 保存設定"]);
}

#[test]
fn accessible_names_of_icons_and_calendar_days_are_not_labels() {
    let days = vec![
        button("1 February 2028", (0, 2, 2, 1)),
        button("2 February 2028", (3, 2, 2, 1)),
    ];
    let picker = with(
        group((0, 5, 20, 1), vec![button("Time 09:30", (4, 5, 7, 1))]),
        "value",
        json!({"text": "09:30", "sensitivity": "public"}),
    );
    // A private-use glyph has no known width.
    let icon = button("\u{f0156}\u{f0156}", (30, 5, 1, 1));
    assert!(check(vec![group((0, 2, 20, 1), days), picker, icon]).is_empty());
}

#[test]
fn controls_drawn_over_each_other_are_reported_once() {
    let findings = check(vec![group(
        (0, 4, 20, 8),
        vec![
            id(button("Cancel", (0, 4, 20, 1)), "cancel"),
            id(button("Save", (0, 4, 20, 1)), "save"),
        ],
    )]);
    assert_eq!(summary(&findings), ["error overlapping_controls save"]);
    assert_eq!(findings[0]["related"]["id"], "cancel");

    let findings = check(vec![
        button("Left side", (0, 4, 12, 1)),
        group((0, 0, 40, 12), vec![button("Right side", (10, 4, 14, 1))]),
    ]);
    assert_eq!(
        summary(&findings),
        ["warning overlapping_controls Right side"]
    );
}

#[test]
fn layers_and_composites_may_overlap() {
    let under = button("Under", (2, 4, 20, 1));
    let popup = layer(
        group((0, 3, 30, 4), vec![button("Choice", (2, 4, 20, 1))]),
        0,
    );
    let window = with(
        group((0, 3, 30, 4), vec![button("Reply", (2, 4, 20, 1))]),
        "name",
        json!("Chat"),
    );
    let combo = with(
        node("combo_box", Some("Town"), (0, 8, 40, 3)),
        "children",
        json!([node("text_box", None, (0, 8, 40, 3))]),
    );
    assert!(check(vec![under, popup, window, combo]).is_empty());
}

#[test]
fn hidden_focus_is_reported_once_and_apart_from_other_hidden_controls() {
    let focused = |node| with(node, "focused", json!(true));
    // The box and its text box have focus together.
    let combo = with(
        focused(node("combo_box", Some("Town"), (2, 2, 8, 0))),
        "children",
        json!([focused(node("text_box", None, (2, 2, 8, 0)))]),
    );
    let findings = check(vec![group(
        (2, 2, 36, 8),
        vec![combo, button("Ok", (2, 2, 8, 0))],
    )]);
    assert_eq!(
        summary(&findings),
        ["error focus_hidden Town", "error hidden_control Ok"]
    );
    assert_eq!(findings[1]["count"], 1);

    let view = with(
        node("scroll_view", None, (0, 0, 40, 6)),
        "children",
        json!([clip(
            focused(button("Scrolled away", (0, 7, 20, 1))),
            (0, 7, 20, 0)
        )]),
    );
    assert!(check(vec![view]).is_empty());
}

#[test]
fn an_open_modal_needs_focus_and_covers_the_rest() {
    let behind = || button("Behind", (0, 0, 2, 1));
    let dialog = |ok| modal((0, 3, 40, 6), vec![ok]);
    let ok = || button("Ok", (2, 6, 8, 1));

    let findings = check(vec![behind(), dialog(ok())]);
    assert_eq!(summary(&findings), ["warning modal_without_focus Confirm"]);
    assert!(check(vec![behind(), dialog(with(ok(), "focused", json!(true)))]).is_empty());

    // Nothing to focus, so nothing is missing.
    let notice = node("text", Some("Saved"), (2, 5, 5, 1));
    assert!(check(vec![behind(), dialog(notice)]).is_empty());
}

#[test]
fn ids_are_needed_where_no_selector_is_unique() {
    let delete = |y| button("Delete", (20, y, 10, 1));
    let findings = check(vec![
        button("Add", (0, 0, 7, 1)),
        delete(1),
        delete(2),
        id(delete(3), "last"),
        // An ID on a wrapper around one control is enough.
        id(group((20, 4, 10, 1), vec![delete(4)]), "wrapped"),
    ]);
    assert_eq!(summary(&findings), ["warning missing_automation_id Delete"]);
    assert_eq!(findings[0]["count"], 2);

    let findings = check(vec![
        id(button("A", (0, 0, 5, 1)), "same"),
        id(node("text", Some("B"), (0, 1, 5, 1)), "same"),
    ]);
    assert_eq!(summary(&findings), ["error duplicate_automation_id same"]);
    assert_eq!(findings[0]["count"], 2);
}

#[test]
fn findings_do_not_repeat_private_content() {
    let private = |node, sensitivity| {
        with(
            node,
            "value",
            json!({"text": "hunter2", "sensitivity": sensitivity}),
        )
    };
    let mut vault = group(
        (0, 0, 20, 2),
        vec![
            button("hunter2 hunter2", (0, 0, 3, 1)),
            button("hunter2", (0, 1, 9, 0)),
        ],
    );
    vault["description"] = json!("hunter2");
    let findings = check(vec![
        private(vault, "sensitive"),
        private(node("text_box", Some("hunter2"), (0, 5, 9, 0)), "masked"),
        node("text", Some("hunter2"), (25, 5, 9, 0)),
    ]);
    let codes = |code: &str| findings.iter().filter(|f| f["code"] == code).count();
    assert_eq!(codes("hidden_control"), 2, "{findings:?}");
    assert_eq!(codes("name_does_not_fit"), 1, "{findings:?}");
    let text = json!(findings).to_string();
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!text.contains("name_width"), "{text}");
}

#[test]
fn unknown_snapshots_do_not_pass_as_clean() {
    let findings = analyze(&json!({"schema": "tui-lipan.semantic/3", "root": {}}));
    assert_eq!(summary(&findings), ["error unsupported_snapshot -"]);
}
