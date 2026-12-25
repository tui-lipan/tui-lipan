//! Replies as text. The JSON of `--json` holds the same facts.
use std::fmt::Write;

use serde_json::Value;

use super::tree::{children, cut, role};

/// Changes to show per step before pointing at the history.
const SHORT: usize = 8;

pub(super) fn render(reply: &Value) -> String {
    let mut out = String::new();
    write_reply(&mut out, reply);
    // Names, values and stderr come from the app. Keep them from controlling
    // the terminal.
    out.replace(|c: char| c.is_control() && c != '\n', "\u{fffd}")
}

fn write_reply(out: &mut String, reply: &Value) {
    let items = |key: &str| reply[key].as_array().into_iter().flatten();
    let command = reply["command"].as_str().unwrap_or_default();
    if let Some(error) = reply["error"].as_str() {
        for step in items("steps") {
            write_step(out, step, SHORT);
        }
        line(out, 1, format_args!("✗ {error}"));
        return;
    }
    match command {
        "start" | "restart" => {
            let steps = &reply["scenario_steps"];
            let loaded = match steps.as_u64() {
                Some(0) | None => "no scenario".into(),
                Some(1) => "1 step loaded".into(),
                Some(steps) => format!("{steps} steps loaded"),
            };
            let viewport = reply["viewport"].as_str().unwrap_or_default();
            line(
                out,
                1,
                format_args!("✓ App running  ·  {viewport}  ·  {loaded}"),
            );
        }
        "scenario" => {
            for step in items("scenario") {
                let next = step["scenario_step"] == reply["next"];
                let mark = if next { "→" } else { " " };
                let number = &step["scenario_step"];
                line(out, 1, format_args!("{mark} {number}  {}", title(step)));
            }
        }
        "tree" => {
            for node in items("nodes") {
                write_tree(out, node, 1);
            }
        }
        "inspect" => write_details(out, reply),
        "history" => {
            let limit = if items("history").count() == 1 {
                usize::MAX
            } else {
                SHORT
            };
            for step in items("history") {
                write_step(out, step, limit);
            }
            if items("history").next().is_none() {
                line(out, 1, format_args!("No steps yet"));
            }
        }
        "drop" => {
            let step = &reply["step"];
            line(
                out,
                1,
                format_args!("✓ Step {step} stays out of the saved file"),
            );
            if reply["changed_app"] == true {
                line(
                    out,
                    2,
                    format_args!("It changed the app, so the later steps may replay differently."),
                );
            }
        }
        "save" => write_saved(out, reply),
        "snapshot" => {
            let path = reply["path"].as_str().unwrap_or_default();
            line(out, 1, format_args!("✓ Saved semantic snapshot to {path}"));
        }
        "png" => {
            let path = reply["path"].as_str().unwrap_or_default();
            line(
                out,
                1,
                format_args!("✓ Saved {path}. Pixels can show private values."),
            );
        }
        "log" => {
            let log = reply["log"].as_str().unwrap_or_default();
            if log.is_empty() {
                line(out, 1, format_args!("The app wrote nothing to stderr"));
            }
            for text in log.lines() {
                line(out, 1, format_args!("{text}"));
            }
        }
        "help" => {
            for command in items("commands") {
                let (usage, about) = (&command["usage"], &command["about"]);
                let (usage, about) = (usage.as_str().unwrap_or(""), about.as_str().unwrap_or(""));
                line(out, 1, format_args!("{usage:<20}{about}"));
            }
            let selectors = reply["selectors"].as_str().unwrap_or_default();
            line(out, 1, format_args!("\n  A SELECTOR is {selectors}."));
        }
        "quit" => {}
        _ => {
            for step in items("steps") {
                write_step(out, step, SHORT);
            }
            let (next, total) = (&reply["next"], &reply["scenario_steps"]);
            if let (Some(next), Some(total)) = (next.as_u64(), total.as_u64()) {
                if next > total {
                    line(out, 1, format_args!("End of the scenario"));
                } else {
                    line(out, 1, format_args!("Next is step {next} of {total}"));
                }
            }
        }
    }
}

fn line(out: &mut String, indent: usize, text: std::fmt::Arguments<'_>) {
    let _ = writeln!(out, "{}{text}", "  ".repeat(indent));
}

fn quoted(value: &Value) -> String {
    match value.as_str() {
        Some(text) => format!("{:?}", cut(text, 80)),
        None if value["character"].is_u64() => format!("{}:{}", value["line"], value["character"]),
        None if value["w"].is_u64() => rect(value),
        None if value.is_null() => "none".into(),
        None => value.to_string(),
    }
}

/// A place in the code, in the form editors and terminals open.
fn source(place: &Value) -> String {
    let file = place["file"].as_str().unwrap_or_default();
    let mut out = format!("{file}:{}:{}", place["line"], place["column"]);
    if let Some(component) = place["component"].as_str() {
        let _ = write!(out, " in {component}");
    }
    out
}

fn join(list: &[Value], separator: &str) -> String {
    let texts: Vec<_> = list.iter().filter_map(Value::as_str).collect();
    texts.join(separator)
}

fn rect(bounds: &Value) -> String {
    let size = format!("{}x{}", bounds["w"], bounds["h"]);
    match (bounds["x"].as_i64(), bounds["y"].as_i64()) {
        (Some(x), Some(y)) => format!("{x},{y} {size}"),
        _ => size,
    }
}

fn label(node: &Value) -> String {
    let mut label = role(node);
    if let Some(id) = node["automation_id"].as_str().or(node["id"].as_str()) {
        let _ = write!(label, " #{id}");
    }
    if let Some(name) = node["name"].as_str().filter(|name| !name.is_empty()) {
        let _ = write!(label, " {:?}", cut(name, 60));
    }
    label
}

/// One control on one line, with the states that are not at their default.
fn summary(node: &Value) -> String {
    let mut out = label(node);
    let value = &node["value"];
    if let Some(text) = value["text"].as_str() {
        let _ = write!(out, " = {:?}", cut(text, 60));
    } else if !value.is_null() && value["sensitivity"] != "public" {
        out.push_str(" = (private)");
    }
    let _ = write!(out, "  {}", rect(&node["bounds"]));
    for (key, unusual, word) in [
        ("focused", true, "focused"),
        ("enabled", false, "disabled"),
        ("read_only", true, "read-only"),
        ("invalid", true, "invalid"),
        ("busy", true, "busy"),
        ("modal", true, "modal"),
        ("selected", true, "selected"),
        ("expanded", true, "expanded"),
        ("expanded", false, "collapsed"),
    ] {
        if node[key] == unusual {
            let _ = write!(out, "  {word}");
        }
    }
    match node["checked"].as_str() {
        Some("true") => out.push_str("  checked"),
        Some("false") => out.push_str("  unchecked"),
        Some(_) => out.push_str("  partly checked"),
        None => {}
    }
    if node["in_view"] == false {
        out.push_str("  out of view");
    } else if node["clipped_bounds"] != node["bounds"] {
        let _ = write!(out, "  clipped to {}", rect(&node["clipped_bounds"]));
    }
    if node["covered"] == true {
        out.push_str("  covered");
    }
    out
}

/// Containers without a name, ID, value or focus only add depth.
fn write_tree(out: &mut String, node: &Value, indent: usize) {
    let plain = matches!(node["role"].as_str(), Some("group" | "generic"))
        && node["automation_id"].is_null()
        && node["value"].is_null()
        && node["focused"] == false
        && node["name"].as_str().is_none_or(str::is_empty);
    if !plain {
        line(out, indent, format_args!("{}", summary(node)));
    }
    for child in children(node) {
        write_tree(out, child, indent + usize::from(!plain));
    }
}

fn write_details(out: &mut String, reply: &Value) {
    let node = &reply["node"];
    line(out, 1, format_args!("{}", summary(node)));
    let parents: Vec<_> = reply["parents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(label)
        .collect();
    line(out, 2, format_args!("inside  {}", parents.join(" › ")));
    for key in ["description", "actions", "range", "table", "level"] {
        let value = &node[key];
        let text = match value.as_array() {
            Some(list) => join(list, ", "),
            None => quoted(value),
        };
        if !value.is_null() && !text.is_empty() {
            line(out, 2, format_args!("{key}  {text}"));
        }
    }
    let text = &node["text"];
    if !text["caret"].is_null() {
        line(out, 2, format_args!("caret  {}", quoted(&text["caret"])));
    }
    let first = text["first_line"].as_u64().unwrap_or(0);
    for (index, row) in (first..).zip(text["lines"].as_array().into_iter().flatten()) {
        let row = row["text"].as_str().unwrap_or_default();
        line(out, 2, format_args!("{index:>4} │ {row}"));
    }
    for (key, value) in reply["devtools"].as_object().into_iter().flatten() {
        let text = match value.as_array() {
            Some(path) => join(path, " › "),
            None if value["name"].is_string() => quoted(&value["name"]),
            None if value["file"].is_string() => source(value),
            None => quoted(value),
        };
        // The first line has the ID and place already.
        let known = matches!(key.as_str(), "automation_id" | "bounds" | "visible");
        if !value.is_null() && !text.is_empty() && !known {
            line(out, 2, format_args!("{key}  {text}"));
        }
    }
}

/// What a step does, after its name if it has one.
fn title(step: &Value) -> String {
    let (kind, content) = if let Some(script) = step["act"].as_str() {
        ("act", script.to_owned())
    } else if !step["expect"].is_null() {
        ("expect", step["expect"].to_string())
    } else if let Some(id) = step["screenshot"].as_str() {
        ("screenshot", id.to_owned())
    } else {
        ("private input", String::new())
    };
    let name = step["name"].as_str().unwrap_or(kind);
    let name = if name == kind || (step["redacted"] == true && matches!(name, "act" | "expect")) {
        String::new()
    } else {
        format!("{name}  ·  ")
    };
    format!("{name}{kind} {}", cut(&content, 160))
        .trim_end()
        .into()
}

fn write_step(out: &mut String, step: &Value, limit: usize) {
    let ok = step["ok"] == true;
    let mark = if ok { "✓" } else { "✗" };
    let dropped = if step["dropped"] == true {
        "  (dropped)"
    } else {
        ""
    };
    let source = match step["scenario_step"].as_u64() {
        Some(number) => format!("  ·  file step {number}"),
        None => String::new(),
    };
    let (number, title) = (&step["step"], title(step));
    line(
        out,
        1,
        format_args!("{mark} {number}  {title}{source}{dropped}"),
    );
    if let Some(error) = step["error"].as_str() {
        line(out, 3, format_args!("{error}"));
    }
    for target in step["targets"].as_array().into_iter().flatten() {
        let selector = target["selector"].as_str().unwrap_or_default();
        for node in target["nodes"].as_array().into_iter().flatten() {
            line(out, 3, format_args!("{selector} is {}", summary(node)));
        }
        if let Some(ids) = target["ids"].as_array().filter(|ids| !ids.is_empty()) {
            line(
                out,
                3,
                format_args!("{selector} is missing. IDs on screen: {}", join(ids, " ")),
            );
        }
    }
    if !ok && !step["focused"].is_null() {
        line(
            out,
            3,
            format_args!("Focus is on {}", summary(&step["focused"])),
        );
    }
    if step["redacted"] == true {
        line(
            out,
            3,
            format_args!(
                "Text not kept. It may have reached a private control. Focus a public one first."
            ),
        );
    }
    let background = step["background"].as_array().map_or(&[][..], Vec::as_slice);
    if !background.is_empty() {
        line(out, 3, format_args!("Before this step, on its own:"));
        for change in background.iter().take(limit) {
            write_change(out, change);
        }
        let hidden = background.len().saturating_sub(limit);
        if hidden > 0 {
            line(
                out,
                3,
                format_args!("{hidden} more changes in history {number}"),
            );
        }
        line(out, 3, format_args!("During this step:"));
    }
    let changes = step["changes"].as_array().map_or(&[][..], Vec::as_slice);
    for change in changes.iter().take(limit) {
        write_change(out, change);
    }
    let hidden = changes.len().saturating_sub(limit);
    if hidden > 0 {
        line(
            out,
            3,
            format_args!("{hidden} more changes in history {number}"),
        );
    }
    if let Some(omitted) = step["changes_omitted"].as_u64().filter(|n| *n > 0) {
        line(out, 3, format_args!("{omitted} further changes left out"));
    }
    if let Some(moved) = step["moved"].as_u64().filter(|moved| *moved > 0) {
        line(
            out,
            3,
            format_args!("{moved} without an ID moved or resized"),
        );
    }
    let acted = background.is_empty() && step["expect"].is_null() && step["screenshot"].is_null();
    if ok && acted && changes.is_empty() && step["moved"] == 0 {
        line(out, 3, format_args!("Nothing changed"));
    }
    let trace = &step["trace"];
    if !trace.is_null() {
        let [event, target, handler] =
            ["event", "target", "handler"].map(|key| trace[key].as_str().unwrap_or("none"));
        line(
            out,
            3,
            format_args!("trace {event} → {target} · handled by {handler}"),
        );
        for part in trace["steps"].as_array().into_iter().flatten() {
            let name = part["step"].as_str().unwrap_or_default();
            let component = part["component"].as_str().unwrap_or_default();
            let (at, took) = (&part["at_us"], &part["took_us"]);
            line(
                out,
                4,
                format_args!("at {at} µs  {name} {component}  took {took} µs"),
            );
        }
        if trace["finished"] == false {
            line(
                out,
                4,
                format_args!("a command was still running at the deadline"),
            );
        }
    }
}

fn write_change(out: &mut String, change: &Value) {
    match change["change"].as_str() {
        Some("resized") => {
            let (before, after) = (rect(&change["before"]), rect(&change["after"]));
            line(out, 3, format_args!("~ viewport {before} → {after}"));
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
            line(
                out,
                3,
                format_args!("~ {}  {}", label(change), fields.join(" · ")),
            );
        }
        kind => {
            let mark = if kind == Some("added") { "+" } else { "-" };
            let value = match change["value"].as_str() {
                Some(value) => format!(" = {:?}", cut(value, 60)),
                None => String::new(),
            };
            line(out, 3, format_args!("{mark} {}{value}", label(change)));
        }
    }
}

fn write_saved(out: &mut String, reply: &Value) {
    let path = reply["path"].as_str().unwrap_or_default();
    line(
        out,
        1,
        format_args!("✓ Saved {} steps to {path}", reply["saved_steps"]),
    );
    let numbers = |key: &str| -> Option<String> {
        let list = reply[key].as_array().filter(|list| !list.is_empty())?;
        let list: Vec<_> = list.iter().map(Value::to_string).collect();
        Some(list.join(", "))
    };
    if let Some(steps) = numbers("failing") {
        line(
            out,
            2,
            format_args!(
                "Failed here: {steps}. Replay stops at the first failure. Leave a step out with drop."
            ),
        );
    }
    if let Some(steps) = numbers("redacted") {
        line(
            out,
            2,
            format_args!("Private input: {steps}. Replace these steps before replay."),
        );
    }
    if let Some(steps) = numbers("traced") {
        line(
            out,
            2,
            format_args!(
                "Traced: {steps}. Trace waits for background work but replay does not. Add wait-for steps."
            ),
        );
    }
    if let Some(steps) = numbers("screenshots") {
        line(
            out,
            2,
            format_args!("Screenshots: {steps}. Pass the original --baseline-dir to compare them."),
        );
    }
}
