//! Offline widget reference for people and coding agents.
//!
//! `api.json` is generated from the framework source by
//! `scripts/generate-widget-api.py`. Descriptions come from the bundled guides.

mod docs;
#[cfg(test)]
mod tests;
mod text;

use serde_json::{Map, Value, json};
use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

const HELP: &str = "lipan widgets [--json]
lipan describe <widget or type> [--json]

List the widgets in this tui-lipan release, or show one widget's builders,
defaults, callback payloads, Cargo features and examples. Works offline.
Names ignore case and separators. Describe a companion type the same way.

  lipan describe TextArea
  lipan describe text-area --json
  lipan describe TextAreaEvent";

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A failure with a stable code for tools and close names to try next.
struct Failure {
    code: &'static str,
    message: String,
    suggestions: Vec<String>,
}

struct Catalog {
    index: Vec<docs::Indexed>,
    api: Value,
}

pub fn run(describe: bool, args: &[OsString]) -> ExitCode {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return print(HELP, ExitCode::SUCCESS);
    }
    let json = args.iter().any(|arg| arg == "--json");
    match report(describe, args) {
        Ok(mut value) => {
            if !json {
                return print(&text::render(&value), ExitCode::SUCCESS);
            }
            value["version"] = json!(1);
            value["ok"] = json!(true);
            value["tui_lipan"] = json!(VERSION);
            print(&value.to_string(), ExitCode::SUCCESS)
        }
        Err(failure) => {
            if json {
                let value = json!({
                    "version": 1,
                    "ok": false,
                    "code": failure.code,
                    "error": failure.message,
                    "suggestions": failure.suggestions,
                });
                return print(&value.to_string(), ExitCode::FAILURE);
            }
            eprintln!("lipan: {}", failure.message);
            if failure.code == "usage" {
                eprintln!("\n{HELP}");
            }
            if !failure.suggestions.is_empty() {
                eprintln!("Did you mean {}?", failure.suggestions.join(", "));
            }
            ExitCode::FAILURE
        }
    }
}

/// Write everything at once. A closed pipe, as in `lipan widgets | head`, is fine.
fn print(text: &str, code: ExitCode) -> ExitCode {
    match writeln!(io::stdout().lock(), "{}", text.trim_end()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            eprintln!("lipan: {error}");
            ExitCode::FAILURE
        }
        _ => code,
    }
}

fn report(describe: bool, args: &[OsString]) -> Result<Value, Failure> {
    let usage = |message: &str| Failure {
        code: "usage",
        message: message.into(),
        suggestions: Vec::new(),
    };
    let mut name = String::new();
    for arg in args.iter().filter(|arg| *arg != "--json") {
        let arg = arg.to_string_lossy();
        if arg.starts_with('-') {
            return Err(usage(&format!("unknown option {arg}")));
        }
        name.push_str(&arg);
    }
    let catalog = Catalog::load();
    match (describe, name.is_empty()) {
        (true, false) => catalog.describe(&name),
        (true, true) => Err(usage("name a widget to describe")),
        (false, true) => Ok(catalog.list()),
        (false, false) => Err(usage(&format!(
            "widgets takes no name. Try lipan describe {name}"
        ))),
    }
}

impl Catalog {
    fn load() -> Self {
        Self {
            index: docs::index(),
            api: serde_json::from_str(include_str!("api.json")).expect("generated JSON is valid"),
        }
    }

    fn list(&self) -> Value {
        let widgets: Vec<_> = self
            .index
            .iter()
            .map(|widget| {
                let mut row = json!({
                    "name": widget.name,
                    "category": widget.category,
                    "description": widget.description,
                });
                copy(
                    &mut row,
                    &self.api["widgets"][widget.name],
                    &["features", "cfg"],
                );
                row
            })
            .collect();
        json!({ "widgets": widgets })
    }

    fn describe(&self, query: &str) -> Result<Value, Failure> {
        let wanted = normalize(query);
        if let Some(widget) = self.index.iter().find(|w| normalize(w.name) == wanted) {
            return Ok(json!({ "widget": self.widget(widget) }));
        }
        if let Some((name, api)) = self.types().iter().find(|(n, _)| normalize(n) == wanted) {
            return Ok(json!({ "type": self.companion(name, api) }));
        }
        Err(Failure {
            code: "unknown_widget",
            message: format!("no widget or companion type named {query}. Run lipan widgets"),
            suggestions: self.suggest(&wanted),
        })
    }

    fn types(&self) -> &Map<String, Value> {
        self.api["types"].as_object().expect("types are an object")
    }

    fn widget(&self, widget: &docs::Indexed) -> Value {
        let name = widget.name;
        let mut out = self.api["widgets"][name].clone();
        let link = str(&out["guide"]).to_owned();
        let section = docs::section(name, &link);
        for group in ["properties", "callbacks"] {
            for entry in out[group].as_array_mut().into_iter().flatten() {
                let guide = entry["name"]
                    .as_str()
                    .and_then(|n| section.properties.get(n));
                if let Some(text) = guide {
                    entry["description"] = json!(text);
                }
            }
        }
        out["name"] = json!(name);
        out["category"] = json!(widget.category);
        out["description"] = json!(widget.description);
        out["import"] = json!(format!("tui_lipan::prelude::{name}"));
        out["source"] = source(&out["source"]);
        out["api_url"] = json!(format!(
            "https://docs.rs/tui-lipan/{VERSION}/tui_lipan/struct.{name}.html"
        ));
        out["guide"] = json!(guide_url(&link));
        // Two samples show the usual shape. The guide has the rest.
        out["snippets"] = json!(section.snippets.iter().take(2).collect::<Vec<_>>());
        for example in out["examples"].as_array_mut().into_iter().flatten() {
            let mut command = format!("cargo run --example {}", str(&example["name"]));
            if let Some(features) = example["features"].as_array() {
                let names: Vec<_> = features.iter().filter_map(Value::as_str).collect();
                command.push_str(&format!(" --features {}", names.join(",")));
            }
            example["command"] = json!(command);
            example["url"] = source(&example["path"])["url"].take();
        }
        let types: Map<_, _> = out["types"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|name| (name.to_owned(), outline(&self.types()[name])))
            .collect();
        out["types"] = Value::Object(types);
        if out["element"] == true {
            out["element_methods"] = self.api["element_methods"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|method| method["signature"].clone())
                .collect();
        }
        let fields = out.as_object_mut().expect("widget entries are objects");
        fields.remove("element");
        fields.retain(|_, value| !value.as_array().is_some_and(Vec::is_empty));
        out
    }

    fn companion(&self, name: &str, api: &Value) -> Value {
        let mut out = api.clone();
        out["name"] = json!(name);
        out["source"] = source(&api["source"]);
        out["used_by"] = self
            .index
            .iter()
            .filter(|widget| {
                self.api["widgets"][widget.name]["types"]
                    .as_array()
                    .is_some_and(|types| types.iter().any(|t| t == name))
            })
            .map(|widget| widget.name)
            .collect();
        out
    }

    /// Rank names that contain the query or nearly match it, then descriptions.
    fn suggest(&self, wanted: &str) -> Vec<String> {
        if wanted.is_empty() {
            return Vec::new();
        }
        let rank = |name: &str| {
            let name = normalize(name);
            let distance = edit_distance(&name, wanted);
            if name.starts_with(wanted) || distance <= wanted.chars().count().div_ceil(3) {
                Some((0, distance))
            } else if name.contains(wanted) || wanted.starts_with(&name) {
                Some((1, distance))
            } else {
                None
            }
        };
        let mut found: Vec<_> = self
            .index
            .iter()
            .filter_map(|widget| {
                let described = || {
                    let text = normalize(&widget.description);
                    (wanted.len() > 3 && text.contains(wanted)).then_some((2, 0))
                };
                Some((rank(widget.name).or_else(described)?, widget.name))
            })
            .collect();
        if found.is_empty() {
            found.extend(
                self.types()
                    .keys()
                    .filter_map(|name| Some((rank(name)?, name.as_str()))),
            );
        }
        found.sort();
        found
            .into_iter()
            .take(5)
            .map(|(_, name)| name.into())
            .collect()
    }
}

/// Reduce a companion type to its shape. `lipan describe` has the details.
fn outline(api: &Value) -> Value {
    let mut out = json!({});
    copy(
        &mut out,
        api,
        &["kind", "import", "definition", "features", "cfg"],
    );
    for (group, show) in [
        (
            "fields",
            (|f| format!("{}: {}", str(&f["name"]), str(&f["type"]))) as fn(&Value) -> _,
        ),
        ("variants", |v| {
            format!("{}{}", str(&v["name"]), str(&v["data"]))
        }),
        ("constructors", |c| str(&c["signature"]).to_owned()),
    ] {
        if let Some(entries) = api[group].as_array() {
            out[group] = entries.iter().map(show).collect();
        }
    }
    out
}

/// Read a string from the generated data, or nothing where it has none.
fn str(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn copy(to: &mut Value, from: &Value, keys: &[&str]) {
    for key in keys {
        if !from[key].is_null() {
            to[key] = from[key].clone();
        }
    }
}

fn source(path: &Value) -> Value {
    let path = str(path);
    json!({
        "path": path,
        "url": format!("https://github.com/tui-lipan/tui-lipan/blob/v{VERSION}/{path}"),
    })
}

/// The docs site joins repeated hyphens that the guide links keep.
fn guide_url(link: &str) -> String {
    let (page, anchor) = link.split_once('#').unwrap_or((link, ""));
    let anchor: Vec<_> = anchor.split('-').filter(|part| !part.is_empty()).collect();
    format!(
        "https://docs.tui-lipan.dev/{}#{}",
        page.trim_end_matches(".md"),
        anchor.join("-")
    )
}

/// Accept `text-area`, `Text Area` and `tui_lipan::TextArea`.
fn normalize(name: &str) -> String {
    name.rsplit("::")
        .next()
        .unwrap_or(name)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.chars().collect();
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let substituted = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = substituted.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
