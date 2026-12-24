//! Plain output for people. The JSON form carries the same data.

use super::str;
use serde_json::Value;
use std::fmt::Write;

pub fn render(report: &Value) -> String {
    let mut out = String::new();
    if let Some(widgets) = report["widgets"].as_array() {
        list(&mut out, widgets);
    } else if report["widget"].is_object() {
        widget(&mut out, &report["widget"]);
    } else {
        companion(&mut out, &report["type"]);
    }
    out
}

fn list(out: &mut String, widgets: &[Value]) {
    let width = widgets.iter().map(|w| str(&w["name"]).len()).max();
    let mut category = "";
    for widget in widgets {
        if str(&widget["category"]) != category {
            category = str(&widget["category"]);
            line(out, &format!("\n{category}"));
        }
        let text = format!(
            "  {:width$}  {}{}",
            str(&widget["name"]),
            str(&widget["description"]),
            gate(widget),
            width = width.unwrap_or(0),
        );
        line(out, &text);
    }
    line(out, "\nRun lipan describe <widget> for its API.");
    *out = out.trim_start().to_owned();
}

fn widget(out: &mut String, widget: &Value) {
    header(out, widget, str(&widget["category"]));
    line(out, &format!("  Guide   {}", str(&widget["guide"])));
    line(out, &format!("  API     {}", str(&widget["api_url"])));
    members(out, "Constructors", &widget["constructors"]);
    members(out, "Properties", &widget["properties"]);
    members(out, "Callbacks", &widget["callbacks"]);
    members(out, "Methods", &widget["methods"]);
    if let Some(types) = widget["types"]
        .as_object()
        .filter(|types| !types.is_empty())
    {
        line(out, "\nTypes (lipan describe <type> for details)");
        for (name, api) in types {
            let shape = match str(&api["kind"]) {
                "alias" => str(&api["definition"]).to_owned(),
                "enum" => words(&api["variants"], " | "),
                kind if api["fields"].is_array() => {
                    format!("{kind} {{ {} }}", words(&api["fields"], ", "))
                }
                kind => kind.to_owned(),
            };
            line(out, &format!("  {name}  {shape}{}", gate(api)));
        }
    }
    if let Some(methods) = widget["element_methods"].as_array() {
        let names: Vec<_> = methods
            .iter()
            .filter_map(|m| str(m).split(['(', ' ']).nth(2))
            .collect();
        line(out, "\nAlso on every element");
        line(out, &format!("  {}", names.join(", ")));
    }
    for snippet in widget["snippets"].as_array().into_iter().flatten() {
        line(out, "\nExample");
        for code in str(snippet).lines() {
            line(out, &format!("  {code}"));
        }
    }
    if let Some(examples) = widget["examples"].as_array() {
        line(out, "\nRunnable examples in the tui-lipan repository");
        for example in examples {
            line(out, &format!("  {}", str(&example["command"])));
        }
    }
}

fn companion(out: &mut String, api: &Value) {
    header(out, api, str(&api["kind"]));
    if api["definition"].is_string() {
        line(out, &format!("  Alias   {}", str(&api["definition"])));
    }
    if api["used_by"].as_array().is_some_and(|w| !w.is_empty()) {
        line(out, &format!("  Used by {}", words(&api["used_by"], ", ")));
    }
    members(out, "Fields", &api["fields"]);
    members(out, "Variants", &api["variants"]);
    members(out, "Constructors", &api["constructors"]);
    members(out, "Builders", &api["builders"]);
}

fn header(out: &mut String, api: &Value, kind: &str) {
    line(out, &format!("{}  ({kind})", str(&api["name"])));
    line(out, str(&api["description"]));
    line(out, &format!("\n  use {};", str(&api["import"])));
    if let Some(generic) = api["type"].as_str() {
        line(out, &format!("  Type    {generic}"));
    }
    let needs = gate(api);
    if !needs.is_empty() {
        line(out, &format!("  Needs   {}", needs.trim()));
    }
    line(out, &format!("  Source  {}", str(&api["source"]["path"])));
}

fn members(out: &mut String, title: &str, entries: &Value) {
    let Some(entries) = entries.as_array().filter(|entries| !entries.is_empty()) else {
        return;
    };
    line(out, &format!("\n{title}"));
    for entry in entries {
        let mut text = match entry["signature"].as_str() {
            Some(signature) => signature.to_owned(),
            None => str(&entry["name"]).to_owned(),
        };
        if let Some(parameters) = entry["parameters"].as_array() {
            let types: Vec<_> = parameters.iter().map(|p| str(&p["type"])).collect();
            let _ = write!(text, "({})", types.join(", "));
        } else if let Some(kind) = entry["type"].as_str() {
            let _ = write!(text, ": {kind}");
        }
        text.push_str(str(&entry["data"]));
        if let Some(default) = entry["default"].as_str() {
            let _ = write!(text, " = {default}");
        }
        text.push_str(&gate(entry));
        if entry["deprecated"] == true {
            text.push_str("  [deprecated]");
        }
        line(out, &format!("  {text}"));
        if !str(&entry["description"]).is_empty() {
            line(out, &format!("      {}", str(&entry["description"])));
        }
    }
}

/// Name the Cargo features or the full condition an item needs.
fn gate(api: &Value) -> String {
    if let Some(cfg) = api["cfg"].as_str() {
        format!("  [cfg {cfg}]")
    } else if api["features"].is_array() {
        format!("  [feature {}]", words(&api["features"], ", "))
    } else {
        String::new()
    }
}

fn words(values: &Value, separator: &str) -> String {
    let words: Vec<_> = values.as_array().into_iter().flatten().map(str).collect();
    words.join(separator)
}

fn line(out: &mut String, text: &str) {
    let _ = writeln!(out, "{text}");
}
