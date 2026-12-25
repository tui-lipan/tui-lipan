//! Human-readable rendering for `lipan diff`.
use std::fmt::Write;

use serde_json::Value;

use super::compare::{Changes, MAX_CHANGES, cut};

pub(crate) fn render(before: &str, after: &str, changes: &Changes) -> String {
    let mut out = String::new();
    if !changes.has_changes() {
        let _ = writeln!(out, "No semantic changes ({before} → {after})");
    } else {
        let _ = writeln!(out, "Semantic diff: {before} → {after}");
        let parts = summary_parts(changes);
        if !parts.is_empty() {
            let _ = writeln!(out, "  {}", parts.join(" · "));
        }
        for change in &changes.list {
            write_change(&mut out, change);
        }
        if changes.omitted > 0 {
            let _ = writeln!(
                out,
                "  … {} further changes omitted (limit {MAX_CHANGES})",
                changes.omitted
            );
        }
        if changes.moved > 0 {
            let _ = writeln!(out, "  … {} without an ID moved or resized", changes.moved);
        }
    }
    // Names and values come from snapshot files. Keep them from controlling the terminal.
    out.replace(|c: char| c.is_control() && c != '\n', "\u{fffd}")
}

fn summary_parts(changes: &Changes) -> Vec<String> {
    let s = &changes.summary;
    let mut parts = Vec::new();
    for (count, label) in [
        (s.changed, "changed"),
        (s.added, "added"),
        (s.removed, "removed"),
        (s.resized, "viewport resized"),
        (s.moved, "moved without ID"),
        (s.omitted, "omitted"),
        (s.redacted, "redacted"),
    ] {
        if count > 0 {
            parts.push(format!("{count} {label}"));
        }
    }
    parts
}

fn write_change(out: &mut String, change: &Value) {
    match change["change"].as_str() {
        Some("resized") => {
            let (before, after) = (rect(&change["before"]), rect(&change["after"]));
            let _ = writeln!(out, "  ~ viewport {before} → {after}");
        }
        Some("changed") => {
            let fields: Vec<_> = change["fields"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, sides)| {
                    let (before, after) = (quoted(&sides["before"]), quoted(&sides["after"]));
                    format!("{} {before} → {after}", key.replace('_', " "))
                })
                .collect();
            let _ = writeln!(out, "  ~ {}  {}", label(change), fields.join(" · "));
        }
        kind => {
            let mark = if kind == Some("added") { "+" } else { "-" };
            let value = match change["value"].as_str() {
                Some("(redacted)") => " = (redacted)".to_owned(),
                Some(value) => format!(" = {:?}", cut(value, 60)),
                None => String::new(),
            };
            let _ = writeln!(out, "  {mark} {}{value}", label(change));
        }
    }
}

fn label(node: &Value) -> String {
    let mut out = node["role"].as_str().unwrap_or("unknown").replace('_', "-");
    if let Some(id) = node["id"].as_str() {
        let _ = write!(out, " #{id}");
    }
    if let Some(name) = node["name"].as_str().filter(|name| !name.is_empty()) {
        let _ = write!(out, " {:?}", cut(name, 60));
    }
    out
}

fn rect(bounds: &Value) -> String {
    let size = format!("{}x{}", bounds["w"], bounds["h"]);
    match (bounds["x"].as_i64(), bounds["y"].as_i64()) {
        (Some(x), Some(y)) => format!("{x},{y} {size}"),
        _ => size,
    }
}

fn quoted(value: &Value) -> String {
    match value.as_str() {
        Some("(redacted)") => "(redacted)".into(),
        Some(text) => format!("{:?}", cut(text, 80)),
        None if value["character"].is_u64() => format!("{}:{}", value["line"], value["character"]),
        None if value["w"].is_u64() => rect(value),
        None if value.is_array() => {
            let items: Vec<_> = value
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                .collect();
            format!("[{}]", items.join(", "))
        }
        None if value.is_null() => "none".into(),
        None => value.to_string(),
    }
}
