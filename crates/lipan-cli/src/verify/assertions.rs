//! Assertions against the framework's semantic snapshot, including its resolved
//! clip. Re-intersecting every parent would incorrectly clip floating overlays.
use serde_json::Value;
use tui_lipan::Rect;

pub(super) fn validate(expect: &Value) -> Result<(), String> {
    let fields = expect.as_object().ok_or("expected an assertion object")?;
    if expect["id"].as_str().is_none_or(|id| id.trim().is_empty()) {
        return Err("expect needs a nonempty automation id".into());
    }
    for (field, value) in fields {
        let valid = match field.as_str() {
            "id" | "value" => value.is_string(),
            "text_contains" => value.as_str().is_some_and(|s| !s.is_empty()),
            "focused" | "enabled" | "visible" | "unclipped" => value.is_boolean(),
            "min_width" | "min_height" => value.as_u64().is_some_and(|v| v > 0),
            _ => return Err(format!("unknown assertion {field:?}")),
        };
        if !valid {
            return Err(format!("invalid constraint for {field}"));
        }
    }
    Ok(())
}

struct Target<'a> {
    node: &'a Value,
    parent: Option<&'a str>,
    private: bool,
}

fn find<'a>(root: &'a Value, id: &str) -> Result<Target<'a>, String> {
    let mut stack = vec![(root, None, false)];
    let mut found = None;
    while let Some((node, parent, inherited)) = stack.pop() {
        let own = node["automation_id"].as_str();
        let private =
            inherited || (!node["value"].is_null() && node["value"]["sensitivity"] != "public");
        if own == Some(id) {
            if found.is_some() {
                return Err(format!("ambiguous automation id {id:?}"));
            }
            found = Some(Target {
                node,
                parent,
                private,
            });
        }
        let children = node["children"]
            .as_array()
            .ok_or("malformed semantic children")?;
        stack.extend(
            children
                .iter()
                .map(|child| (child, own.or(parent), private)),
        );
    }
    found.ok_or_else(|| format!("automation id {id:?} not found"))
}

fn rect(value: &Value) -> Option<Rect> {
    Some(Rect {
        x: value["x"].as_i64()?.try_into().ok()?,
        y: value["y"].as_i64()?.try_into().ok()?,
        w: value["w"].as_u64()?.try_into().ok()?,
        h: value["h"].as_u64()?.try_into().ok()?,
    })
}

pub(crate) fn check(snapshot: &Value, assertion: &Value) -> Result<(), String> {
    if snapshot["schema"] != "tui-lipan.semantic/2" {
        return Err("expected a tui-lipan.semantic/2 snapshot".into());
    }
    let id = assertion["id"].as_str().ok_or("missing automation id")?;
    let Target {
        node,
        parent,
        private,
    } = find(&snapshot["root"], id)?;
    let viewport = rect(&snapshot["viewport"]).ok_or("invalid viewport")?;
    let bounds = rect(&node["bounds"]).ok_or("invalid bounds")?;
    let clipped = rect(&node["clipped_bounds"])
        .ok_or("invalid clipped bounds")?
        .intersection(&viewport)
        .intersection(&bounds);
    let visible = clipped.w > 0 && clipped.h > 0;
    if node["in_view"] != visible {
        return Err(format!("inconsistent visibility for {id:?}"));
    }

    let mut failures = Vec::new();
    for (key, actual) in [
        ("focused", node["focused"].as_bool()),
        ("enabled", node["enabled"].as_bool()),
        ("visible", Some(visible)),
        ("unclipped", Some(visible && clipped == bounds)),
    ] {
        if let Some(expected) = assertion[key].as_bool() {
            let actual = actual.ok_or_else(|| format!("missing {key} for {id:?}"))?;
            if expected != actual {
                failures.push(format!("{key} expected {expected}, actual {actual}"));
            }
        }
    }
    for (key, actual) in [("min_width", clipped.w), ("min_height", clipped.h)] {
        if let Some(min) = assertion[key].as_u64()
            && u64::from(actual) < min
        {
            failures.push(format!("{key} expected at least {min}, actual {actual}"));
        }
    }

    // Avoid echoing either side of a comparison. Even an unexpected public
    // value can contain user input. An excerpt is never proof of exact equality.
    let text = node["value"]["text"].as_str();
    if assertion.get("value").is_some() || assertion.get("text_contains").is_some() {
        if private {
            failures.push("cannot inspect redacted input".into());
        } else {
            if let Some(expected) = assertion["value"].as_str() {
                if node["truncated"]
                    .as_array()
                    .is_none_or(|keys| keys.iter().any(|k| k == "value"))
                {
                    failures.push("cannot check a truncated value".into());
                } else if text != Some(expected) {
                    failures.push("value differs".into());
                }
            }
            if let Some(needle) = assertion["text_contains"].as_str() {
                let lines = node["text"]["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|line| line["text"].as_str());
                if ![node["name"].as_str(), text]
                    .into_iter()
                    .flatten()
                    .chain(lines)
                    .any(|s| s.contains(needle))
                {
                    failures.push("text missing from snapshot".into());
                }
            }
        }
    }
    if failures.is_empty() {
        return Ok(());
    }
    let parent = parent.map_or_else(|| "none".into(), |p| format!("{p:?}"));
    Err(format!(
        "id {id:?} (parent id {parent}) · {} · {}×{} visible of {}×{}",
        failures.join(", "),
        clipped.w,
        clipped.h,
        bounds.w,
        bounds.h
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::check;

    fn rect(x: i64, y: i64, w: u64, h: u64) -> serde_json::Value {
        json!({"x": x, "y": y, "w": w, "h": h})
    }

    fn node(id: Option<&str>, role: &str, bounds: serde_json::Value) -> serde_json::Value {
        let in_view =
            bounds["w"].as_u64().unwrap_or(0) > 0 && bounds["h"].as_u64().unwrap_or(0) > 0;
        json!({
            "automation_id": id,
            "role": role,
            "name": null,
            "description": null,
            "value": null,
            "focused": false,
            "enabled": true,
            "bounds": bounds,
            "clipped_bounds": bounds,
            "in_view": in_view,
            "actionable": true,
            "actions": ["click"],
            "overlay_order": null,
            "truncated": [],
            "children": []
        })
    }

    fn snapshot(
        viewport: serde_json::Value,
        children: Vec<serde_json::Value>,
    ) -> serde_json::Value {
        let mut root = node(None, "application", viewport.clone());
        root["children"] = serde_json::Value::Array(children);
        json!({
            "schema": "tui-lipan.semantic/2",
            "generation": 1,
            "viewport": viewport,
            "root": root
        })
    }

    #[test]
    fn id_alone_asserts_existence_and_rejects_missing_or_ambiguous_ids() {
        let search = node(Some("search"), "text_box", rect(2, 1, 20, 1));
        let snap = snapshot(rect(0, 0, 80, 24), vec![search.clone()]);

        assert!(check(&snap, &json!({"id": "search"})).is_ok());

        let missing = check(&snap, &json!({"id": "missing"})).unwrap_err();
        assert!(missing.contains("missing"), "{missing}");
        assert!(missing.contains("not found"), "{missing}");

        let dup = snapshot(rect(0, 0, 80, 24), vec![search.clone(), search]);
        let ambiguous = check(&dup, &json!({"id": "search"})).unwrap_err();
        assert!(ambiguous.contains("ambiguous"), "{ambiguous}");
    }

    #[test]
    fn full_assertion_passes_and_ignores_unknown_snapshot_keys() {
        let mut search = node(Some("search"), "text_box", rect(2, 1, 20, 1));
        search["name"] = json!("Search files");
        search["focused"] = json!(true);
        search["enabled"] = json!(true);
        search["value"] = json!({"text": "bar", "sensitivity": "public"});
        search["text"] = json!({
            "line_count": 1,
            "first_line": 0,
            "lines": [{"text": "foo bar", "marker": null, "soft_wrapped": false, "bounds": rect(2, 1, 20, 1)}],
            "caret": {"line": 0, "character": 3},
            "selection_anchor": {"line": 0, "character": 3},
            "read_only": false,
            "multiline": false
        });
        search["future_field"] = json!({"compatible": true});

        let mut toolbar = node(Some("toolbar"), "toolbar", rect(0, 0, 80, 3));
        toolbar["children"] = json!([search]);

        let mut snap = snapshot(rect(0, 0, 80, 24), vec![toolbar]);
        snap["future_root_field"] = json!("ignored");

        let assertion = json!({
            "id": "search",
            "focused": true,
            "visible": true,
            "min_width": 18,
            "min_height": 1,
            "unclipped": true,
            "enabled": true,
            "text_contains": "foo",
            "value": "bar"
        });
        assert!(check(&snap, &assertion).is_ok());
    }

    #[test]
    fn overlay_root_clips_to_viewport_not_non_overlay_ancestor() {
        let mut dialog_btn = node(Some("confirm"), "button", rect(50, 10, 12, 1));
        dialog_btn["overlay_order"] = json!(1);

        let mut dialog = node(Some("dialog"), "dialog", rect(40, 8, 30, 8));
        dialog["overlay_order"] = json!(1);
        dialog["children"] = json!([dialog_btn]);

        // Even if nested inside a narrow non-overlay node, the overlay root floats on viewport.
        let mut trigger_pane = node(Some("sidebar"), "group", rect(0, 0, 20, 24));
        trigger_pane["children"] = json!([dialog]);

        let snap = snapshot(rect(0, 0, 80, 24), vec![trigger_pane]);
        assert!(
            check(
                &snap,
                &json!({"id": "confirm", "visible": true, "unclipped": true, "min_width": 12})
            )
            .is_ok()
        );
    }

    #[test]
    fn never_echoes_sensitive_or_masked_values_or_expected_secrets() {
        // Adversarial snapshot with leaked text under sensitive sensitivity.
        let mut secret = node(Some("api_key"), "text_box", rect(0, 0, 20, 1));
        secret["name"] = json!("API key");
        secret["description"] = json!("hunter2 is invalid");
        secret["value"] = json!({"text": "hunter2", "sensitivity": "sensitive"});
        secret["text"] = json!({
            "line_count": 1,
            "first_line": 0,
            "lines": [{"text": "hunter2", "marker": null, "soft_wrapped": false, "bounds": null}],
            "caret": null,
            "selection_anchor": null,
            "read_only": false,
            "multiline": false
        });

        let mut password = node(Some("password"), "text_box", rect(0, 2, 20, 1));
        password["name"] = json!("Password");
        password["description"] = json!("Wrong password");
        password["value"] = json!({"text": null, "sensitivity": "masked"});

        let mut inner_child = node(Some("nested_secret"), "text", rect(0, 4, 20, 1));
        inner_child["description"] = json!("leaked-child-desc");
        inner_child["value"] = json!({"text": "child-secret", "sensitivity": "public"});

        let mut sensitive_group = node(Some("vault"), "group", rect(0, 4, 20, 4));
        sensitive_group["value"] = json!({"text": null, "sensitivity": "sensitive"});
        sensitive_group["children"] = json!([inner_child]);

        let snap = snapshot(rect(0, 0, 80, 24), vec![secret, password, sensitive_group]);

        for (id, probe) in [
            ("api_key", "hunter2"),
            ("password", "top-secret-pw"),
            ("nested_secret", "child-secret"),
        ] {
            let err = check(&snap, &json!({"id": id, "value": probe})).unwrap_err();
            assert!(!err.contains(probe), "leaked value in error: {err}");
            assert!(!err.contains("hunter2"), "leaked actual secret: {err}");
            assert!(err.contains("redacted"), "{err}");

            let err = check(&snap, &json!({"id": id, "text_contains": probe})).unwrap_err();
            assert!(!err.contains(probe), "leaked probe in error: {err}");
            assert!(!err.contains("hunter2"), "leaked actual secret: {err}");
            assert!(!err.contains("leaked-child-desc"), "leaked desc: {err}");
            assert!(err.contains("redacted"), "{err}");
        }
    }
    #[test]
    fn clipped_controls_identify_the_parent_and_visible_dimensions() {
        let mut search = node(Some("search"), "text_box", rect(0, 1, 30, 1));
        search["clipped_bounds"] = rect(0, 1, 12, 1);
        let mut row = node(Some("toolbar"), "group", rect(0, 1, 12, 1));
        row["children"] = json!([search]);
        let snap = snapshot(rect(0, 0, 80, 24), vec![row]);
        let err = check(
            &snap,
            &json!({"id":"search","min_width":18,"unclipped":true}),
        )
        .unwrap_err();
        for field in ["toolbar", "search", "18", "12", "30", "unclipped"] {
            assert!(err.contains(field), "{err}");
        }
    }

    #[test]
    fn truncated_values_cannot_pass_an_exact_check() {
        let mut search = node(Some("search"), "text_box", rect(0, 1, 30, 1));
        search["value"] = json!({"text":"prefix","sensitivity":"public"});
        search["truncated"] = json!(["value"]);
        let snap = snapshot(rect(0, 0, 80, 24), vec![search]);
        assert!(check(&snap, &json!({"id":"search","value":"prefix"})).is_err());
    }

    #[test]
    fn fails_closed_on_unknown_keys_and_malformed_constraints() {
        for invalid in [
            json!(null),
            json!(["search"]),
            json!({}),
            json!({"id": ""}),
            json!({"id": "   "}),
            json!({"id": 42}),
            json!({"id": "search", "unknown": true}),
            json!({"id": "search", "focused": "true"}),
            json!({"id": "search", "visible": 1}),
            json!({"id": "search", "unclipped": null}),
            json!({"id": "search", "enabled": "yes"}),
            json!({"id": "search", "min_width": 0}),
            json!({"id": "search", "min_width": -5}),
            json!({"id": "search", "min_width": 1.5}),
            json!({"id": "search", "min_width": "18"}),
            json!({"id": "search", "min_height": 0}),
            json!({"id": "search", "min_height": -1}),
            json!({"id": "search", "text_contains": ""}),
            json!({"id": "search", "text_contains": 123}),
            json!({"id": "search", "value": null}),
            json!({"id": "search", "value": 99}),
        ] {
            assert!(
                super::validate(&invalid).is_err(),
                "expected failure for malformed assertion {invalid}"
            );
        }
    }
}
