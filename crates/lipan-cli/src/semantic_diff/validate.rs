//! Validate `tui-lipan.semantic/2` snapshot files before comparison.
//!
//! Strict validation keeps unrelated JSON files (or flat `UiSnapshot` files
//! from `TUI_LIPAN_SNAPSHOT`) from silently appearing equal.
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::Value;

/// Matches the control protocol's 16 MiB reply ceiling.
pub(crate) const MAX_SNAPSHOT_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_TREE_DEPTH: usize = 128;
pub(crate) const MAX_TREE_NODES: usize = 100_000;
const MAX_NODE_ACTIONS: usize = 64;
pub(crate) const SEMANTIC_SCHEMA: &str = "tui-lipan.semantic/2";

/// Read and validate one `tui-lipan.semantic/2` snapshot file with bounded memory.
pub(crate) fn load_snapshot(path: &Path) -> Result<Value, String> {
    let label = path.display().to_string();
    let file = File::open(path).map_err(|err| format!("{label}: cannot open: {err}"))?;
    if file.metadata().is_ok_and(|meta| meta.is_dir()) {
        return Err(format!(
            "{label}: expected a snapshot file, found a directory"
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SNAPSHOT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("{label}: cannot read: {err}"))?;
    if bytes.len() as u64 > MAX_SNAPSHOT_BYTES {
        return Err(format!(
            "{label}: snapshot exceeds the {} MiB limit",
            MAX_SNAPSHOT_BYTES / (1024 * 1024)
        ));
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|err| format!("{label}: invalid JSON: {err}"))?;
    validate_snapshot(&value, &label)?;
    Ok(value)
}

/// Validate a parsed JSON value as a `tui-lipan.semantic/2` snapshot.
pub(crate) fn validate_snapshot(snapshot: &Value, label: &str) -> Result<(), String> {
    let obj = snapshot.as_object().ok_or_else(|| {
        format!("{label}: expected a JSON object with schema {SEMANTIC_SCHEMA:?}")
    })?;

    match obj.get("schema").and_then(Value::as_str) {
        Some(SEMANTIC_SCHEMA) => {}
        Some(other) => {
            return Err(format!(
                "{label}: unsupported snapshot schema {other:?}; expected {SEMANTIC_SCHEMA:?}"
            ));
        }
        None if obj.get("widgets").is_some_and(Value::is_array)
            && obj.get("viewport").is_some_and(Value::is_object) =>
        {
            return Err(format!(
                "{label}: this is a UiSnapshot JSON (from TUI_LIPAN_SNAPSHOT), not a {SEMANTIC_SCHEMA} semantic snapshot; capture semantic JSON with `lipan debug` (`snapshot NEW.json`), control socket `snapshot json`, or `AutomationSession` `CheckpointSink::Json`"
            ));
        }
        None if obj.get("command").is_some_and(Value::is_string)
            && obj.get("ok").is_some_and(Value::is_boolean) =>
        {
            return Err(format!(
                "{label}: this is a `lipan debug` reply wrapper, not a {SEMANTIC_SCHEMA} semantic snapshot; save one with `snapshot NEW.json`"
            ));
        }
        None => {
            return Err(format!(
                "{label}: missing \"schema\": {SEMANTIC_SCHEMA:?}; pass two real semantic snapshot files"
            ));
        }
    }

    check(obj.get("generation").is_some_and(Value::is_u64), || {
        format!("{label}: missing or invalid integer \"generation\"")
    })?;
    let viewport = obj
        .get("viewport")
        .ok_or_else(|| format!("{label}: missing \"viewport\""))?;
    validate_rect(viewport, true)
        .map_err(|reason| format!("{label}: invalid \"viewport\": {reason}"))?;

    let root = obj
        .get("root")
        .ok_or_else(|| format!("{label}: missing \"root\""))?;
    validate_tree(root, label)
}

fn validate_tree(root: &Value, label: &str) -> Result<(), String> {
    let mut stack = vec![(root, 0usize)];
    let mut seen_ids = HashSet::new();
    let mut count = 0usize;

    while let Some((node, depth)) = stack.pop() {
        check(depth <= MAX_TREE_DEPTH, || {
            format!("{label}: semantic tree exceeds maximum depth of {MAX_TREE_DEPTH}")
        })?;
        count += 1;
        check(count <= MAX_TREE_NODES, || {
            format!("{label}: semantic tree exceeds maximum of {MAX_TREE_NODES} nodes")
        })?;
        for child in validate_node(node, label, &mut seen_ids)?.iter().rev() {
            stack.push((child, depth + 1));
        }
    }
    Ok(())
}

fn validate_node<'a>(
    node: &'a Value,
    label: &str,
    seen_ids: &mut HashSet<&'a str>,
) -> Result<&'a [Value], String> {
    let obj = node
        .as_object()
        .ok_or_else(|| format!("{label}: semantic node must be a JSON object"))?;

    for key in ["role", "live"] {
        check(
            obj.get(key)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()),
            || format!("{label}: semantic node missing non-empty {key:?}"),
        )?;
    }
    match obj.get("automation_id") {
        Some(Value::Null) => {}
        Some(Value::String(id)) if !id.is_empty() => check(seen_ids.insert(id.as_str()), || {
            format!("{label}: duplicate automation_id {id:?}")
        })?,
        _ => {
            return Err(format!(
                "{label}: semantic node \"automation_id\" must be null or a non-empty string"
            ));
        }
    }
    for key in ["name", "description"] {
        check(
            matches!(obj.get(key), Some(Value::Null | Value::String(_))),
            || format!("{label}: semantic node {key:?} must be null or a string"),
        )?;
    }
    for key in [
        "focused",
        "enabled",
        "read_only",
        "invalid",
        "busy",
        "modal",
        "in_view",
        "actionable",
    ] {
        check(obj.get(key).is_some_and(Value::is_boolean), || {
            format!("{label}: semantic node {key:?} must be a boolean")
        })?;
    }
    // Snapshots from 0.60 and earlier have no `covered`.
    check(obj.get("covered").is_none_or(Value::is_boolean), || {
        format!("{label}: semantic node \"covered\" must be a boolean")
    })?;
    for key in ["selected", "expanded"] {
        check(
            matches!(obj.get(key), Some(Value::Null | Value::Bool(_))),
            || format!("{label}: semantic node {key:?} must be null or a boolean"),
        )?;
    }
    check(
        matches!(obj.get("checked"), Some(Value::Null))
            || obj
                .get("checked")
                .and_then(Value::as_str)
                .is_some_and(|s| matches!(s, "true" | "false" | "mixed")),
        || {
            format!(
                "{label}: semantic node \"checked\" must be null, \"true\", \"false\", or \"mixed\""
            )
        },
    )?;
    for key in ["level", "overlay_order"] {
        check(
            obj.get(key).is_some_and(|v| v.is_null() || v.is_u64()),
            || format!("{label}: semantic node {key:?} must be null or a non-negative integer"),
        )?;
    }
    for key in ["bounds", "clipped_bounds"] {
        let rect = obj
            .get(key)
            .ok_or_else(|| format!("{label}: semantic node missing {key:?}"))?;
        validate_rect(rect, false)
            .map_err(|reason| format!("{label}: semantic node {key:?}: {reason}"))?;
    }

    let actions = obj
        .get("actions")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{label}: semantic node \"actions\" must be an array"))?;
    check(actions.len() <= MAX_NODE_ACTIONS, || {
        format!("{label}: semantic node \"actions\" exceeds {MAX_NODE_ACTIONS} entries")
    })?;
    check(
        actions
            .iter()
            .all(|a| a.as_str().is_some_and(|s| !s.is_empty())),
        || format!("{label}: semantic node \"actions\" entries must be non-empty strings"),
    )?;
    if let Some(truncated) = obj.get("truncated") {
        check(
            truncated
                .as_array()
                .is_some_and(|l| l.iter().all(Value::is_string)),
            || format!("{label}: semantic node \"truncated\" must be an array of strings"),
        )?;
    }

    validate_value(obj.get("value"), label)?;
    validate_text(obj.get("text"), label)?;
    validate_range(obj.get("range"), label)?;
    validate_table(obj.get("table"), label)?;

    obj.get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("{label}: semantic node \"children\" must be an array"))
}

fn check(cond: bool, err: impl FnOnce() -> String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(err()) }
}

fn validate_rect(value: &Value, positive: bool) -> Result<(), &'static str> {
    let obj = value.as_object().ok_or("expected a rectangle object")?;
    let i = |k| {
        obj.get(k)
            .and_then(Value::as_i64)
            .and_then(|v| i16::try_from(v).ok())
    };
    let u = |k| {
        obj.get(k)
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
    };
    let (Some(_), Some(_), Some(w), Some(h)) = (i("x"), i("y"), u("w"), u("h")) else {
        return Err("expected integer x, y, w, h within terminal bounds");
    };
    if positive && (w == 0 || h == 0) {
        return Err("width and height must be positive");
    }
    Ok(())
}

fn validate_value(value: Option<&Value>, label: &str) -> Result<(), String> {
    match value {
        Some(Value::Null) => Ok(()),
        Some(Value::Object(obj)) => {
            check(
                matches!(obj.get("text"), Some(Value::Null | Value::String(_))),
                || format!("{label}: semantic node \"value.text\" must be null or a string"),
            )?;
            check(
                obj.get("sensitivity")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty()),
                || {
                    format!(
                        "{label}: semantic node \"value.sensitivity\" must be a non-empty string"
                    )
                },
            )
        }
        _ => Err(format!(
            "{label}: semantic node \"value\" must be null or an object"
        )),
    }
}

fn validate_text(value: Option<&Value>, label: &str) -> Result<(), String> {
    match value {
        Some(Value::Null) => Ok(()),
        Some(Value::Object(obj)) => {
            let lines = obj
                .get("lines")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{label}: semantic node \"text.lines\" must be an array"))?;
            check(
                lines.iter().all(|l| {
                    l.as_object()
                        .and_then(|m| m.get("text"))
                        .is_some_and(Value::is_string)
                }),
                || format!("{label}: each \"text.lines\" entry must have a string \"text\""),
            )?;
            for key in ["caret", "selection_anchor"] {
                let ok = match obj.get(key) {
                    None | Some(Value::Null) => true,
                    Some(Value::Object(p)) => {
                        p.get("line").is_some_and(Value::is_u64)
                            && p.get("character").is_some_and(Value::is_u64)
                    }
                    _ => false,
                };
                check(ok, || {
                    format!(
                        "{label}: semantic node \"text.{key}\" must be null or {{line, character}}"
                    )
                })?;
            }
            Ok(())
        }
        _ => Err(format!(
            "{label}: semantic node \"text\" must be null or an object"
        )),
    }
}

fn validate_range(value: Option<&Value>, label: &str) -> Result<(), String> {
    match value {
        Some(Value::Null) => Ok(()),
        Some(Value::Object(obj)) => {
            for key in ["value", "min", "max", "step"] {
                if let Some(v) = obj.get(key) {
                    check(
                        v.is_null() || v.as_f64().is_some_and(f64::is_finite),
                        || {
                            format!(
                                "{label}: semantic node \"range.{key}\" must be null or a number"
                            )
                        },
                    )?;
                }
            }
            Ok(())
        }
        _ => Err(format!(
            "{label}: semantic node \"range\" must be null or an object"
        )),
    }
}

fn validate_table(value: Option<&Value>, label: &str) -> Result<(), String> {
    match value {
        Some(Value::Null) => Ok(()),
        Some(Value::Object(obj)) => {
            for key in ["row_count", "column_count", "row", "column"] {
                if let Some(v) = obj.get(key) {
                    check(v.is_null() || v.is_u64(), || {
                        format!(
                            "{label}: semantic node \"table.{key}\" must be null or a non-negative integer"
                        )
                    })?;
                }
            }
            for key in ["row_id", "column_id", "sort"] {
                if let Some(v) = obj.get(key) {
                    check(v.is_null() || v.is_string(), || {
                        format!("{label}: semantic node \"table.{key}\" must be null or a string")
                    })?;
                }
            }
            Ok(())
        }
        _ => Err(format!(
            "{label}: semantic node \"table\" must be null or an object"
        )),
    }
}
