//! Offline widget reference for people and coding agents.
//!
//! `api.json` is generated from the framework source by
//! `scripts/generate-widget-api.py`. Descriptions come from the bundled guides.

mod docs;
pub(crate) mod registry;
#[cfg(test)]
mod tests;
mod text;

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "lipan widgets [options]
lipan describe <widget or type> [--registry PATH]... [--json]

List the widgets in this tui-lipan release, or show one widget's builders,
defaults, callback payloads, Cargo features and examples. Works offline.
Names ignore case and separators. Describe a companion type the same way.

Options:
  --registry PATH   Load an offline JSON widget catalog (repeatable)
  --search QUERY    Filter widgets by name, category, description, crate, tags or features
  --category NAME   Filter widgets by category
  --feature NAME    Filter widgets requiring a Cargo feature
  --source KIND     Filter widgets by origin: built-in or registry
  --json            Print one versioned JSON document (version 1) to stdout

  lipan describe TextArea
  lipan describe text-area --json
  lipan describe TextAreaEvent
  lipan widgets --registry team-widgets.json --search card
  lipan describe MetricCard --registry team-widgets.json";

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A failure with a stable code for tools and close names to try next.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) suggestions: Vec<String>,
}

#[derive(Default)]
struct Options {
    registries: Vec<PathBuf>,
    filter: ListFilter,
    name: String,
}

#[derive(Default)]
struct ListFilter {
    search: Option<String>,
    category: Option<String>,
    feature: Option<String>,
    source: Option<SourceFilter>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceFilter {
    BuiltIn,
    Registry,
}

struct Catalog {
    index: Vec<docs::Indexed>,
    api: Value,
    registries: registry::LoadedRegistries,
}

pub fn run(describe: bool, args: &[OsString]) -> ExitCode {
    if has_flag(args, &["--help", "-h"]) {
        return print(HELP, ExitCode::SUCCESS);
    }
    let json = has_flag(args, &["--json"]);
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

fn has_flag(args: &[OsString], targets: &[&str]) -> bool {
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        let Some(text) = arg.to_str() else {
            continue;
        };
        if targets.contains(&text) {
            return true;
        }
        if matches!(
            text,
            "--registry" | "--search" | "--category" | "--feature" | "--source"
        ) && iter
            .peek()
            .is_some_and(|next| !next.as_encoded_bytes().starts_with(b"-"))
        {
            let _ = iter.next();
        }
    }
    false
}

fn usage(message: impl Into<String>) -> Failure {
    Failure {
        code: "usage",
        message: message.into(),
        suggestions: Vec::new(),
    }
}

impl Options {
    fn parse(describe: bool, args: &[OsString]) -> Result<Self, Failure> {
        let mut options = Self::default();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            let text = arg.to_string_lossy();
            let (flag, inline) = match text.split_once('=') {
                Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
                _ => (text.as_ref(), None),
            };
            match flag {
                "--json" => {
                    if inline.is_some() {
                        return Err(usage("--json does not take a value"));
                    }
                }
                "--registry" => {
                    let path = take_path_value(flag, inline, &mut iter)?;
                    options.registries.push(path);
                }
                "--search" | "--category" | "--feature" | "--source" => {
                    if describe {
                        return Err(usage(format!(
                            "{flag} is only supported with lipan widgets"
                        )));
                    }
                    let value = take_text_value(flag, inline, &mut iter)?;
                    options.set_filter(flag, value)?;
                }
                _ if text.starts_with('-') => {
                    return Err(usage(format!("unknown option {text}")));
                }
                _ => options.name.push_str(&text),
            }
        }
        Ok(options)
    }

    fn set_filter(&mut self, flag: &str, value: String) -> Result<(), Failure> {
        let repeated = match flag {
            "--search" => self.filter.search.replace(value).is_some(),
            "--category" => self.filter.category.replace(value).is_some(),
            "--feature" => self.filter.feature.replace(value).is_some(),
            "--source" => {
                let source = match value.to_ascii_lowercase().as_str() {
                    "built-in" | "builtin" => SourceFilter::BuiltIn,
                    "registry" => SourceFilter::Registry,
                    _ => return Err(usage("--source must be built-in or registry")),
                };
                self.filter.source.replace(source).is_some()
            }
            _ => return Ok(()),
        };
        if repeated {
            return Err(usage(format!("use {flag} only once")));
        }
        Ok(())
    }
}

fn take_path_value<'a>(
    flag: &str,
    inline: Option<&str>,
    iter: &mut impl Iterator<Item = &'a OsString>,
) -> Result<PathBuf, Failure> {
    match inline {
        Some(value) if !value.is_empty() => Ok(PathBuf::from(value)),
        Some(_) => Err(usage(format!("{flag} requires a file path"))),
        None => iter
            .next()
            .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
            .map(PathBuf::from)
            .ok_or_else(|| usage(format!("{flag} requires a file path"))),
    }
}

fn take_text_value<'a>(
    flag: &str,
    inline: Option<&str>,
    iter: &mut impl Iterator<Item = &'a OsString>,
) -> Result<String, Failure> {
    let raw = match inline {
        Some(value) => value.to_owned(),
        None => iter
            .next()
            .filter(|v| !v.as_encoded_bytes().starts_with(b"-"))
            .map(|v| v.to_string_lossy().into_owned())
            .ok_or_else(|| usage(format!("{flag} requires a value")))?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(usage(format!("{flag} requires a non-empty value")));
    }
    Ok(trimmed.to_owned())
}

fn report(describe: bool, args: &[OsString]) -> Result<Value, Failure> {
    let options = Options::parse(describe, args)?;
    match (describe, options.name.is_empty()) {
        (true, true) => return Err(usage("name a widget to describe")),
        (false, false) => {
            return Err(usage(format!(
                "widgets takes no name. Try lipan describe {}",
                options.name
            )));
        }
        _ => {}
    }
    let catalog = Catalog::load(&options.registries)?;
    if describe {
        catalog.describe(&options.name)
    } else {
        Ok(catalog.list(&options.filter))
    }
}

/// Load and validate explicit offline widget registry files against the
/// built-in widget and companion type namespaces (without computing LSP spans).
pub(crate) fn load_registries(paths: &[PathBuf]) -> Result<registry::LoadedRegistries, Failure> {
    load_registries_inner(paths, false)
}

/// Same as [`load_registries`], plus single-pass O(N) UTF-16 JSON spans for LSP go-to-definition.
pub(crate) fn load_registries_with_spans(
    paths: &[PathBuf],
) -> Result<registry::LoadedRegistries, Failure> {
    load_registries_inner(paths, true)
}

fn load_registries_inner(
    paths: &[PathBuf],
    include_spans: bool,
) -> Result<registry::LoadedRegistries, Failure> {
    if paths.is_empty() {
        return Ok(registry::LoadedRegistries::default());
    }
    let index = docs::index();
    let api: Value =
        serde_json::from_str(include_str!("api.json")).expect("generated JSON is valid");
    load_registries_with_api(paths, &index, &api, include_spans)
}

fn load_registries_with_api(
    paths: &[PathBuf],
    index: &[docs::Indexed],
    api: &Value,
    include_spans: bool,
) -> Result<registry::LoadedRegistries, Failure> {
    if paths.is_empty() {
        return Ok(registry::LoadedRegistries::default());
    }
    let builtin_widgets: HashMap<String, &'static str> = index
        .iter()
        .map(|widget| (normalize(widget.name), widget.name))
        .collect();
    let builtin_types: HashMap<String, String> = api["types"]
        .as_object()
        .expect("types are an object")
        .keys()
        .map(|name| (normalize(name), name.clone()))
        .collect();
    registry::load_all(paths, &builtin_widgets, &builtin_types, include_spans)
}

impl Catalog {
    fn load(registry_paths: &[PathBuf]) -> Result<Self, Failure> {
        let index = docs::index();
        let api: Value =
            serde_json::from_str(include_str!("api.json")).expect("generated JSON is valid");
        let registries = load_registries_with_api(registry_paths, &index, &api, false)?;
        Ok(Self {
            index,
            api,
            registries,
        })
    }

    fn list(&self, filter: &ListFilter) -> Value {
        let mut widgets: Vec<_> = self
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

        for widget in &self.registries.widgets {
            let row = widget.list_row();
            let category = widget.category.as_str();
            if let Some(pos) = widgets
                .iter()
                .rposition(|existing| str(&existing["category"]) == category)
            {
                widgets.insert(pos + 1, row);
            } else {
                widgets.push(row);
            }
        }

        widgets.retain(|row| matches_filter(row, filter));
        let mut out = json!({ "widgets": widgets });
        if !self.registries.summaries.is_empty() {
            out["registries"] = Value::Array(
                self.registries
                    .summaries
                    .iter()
                    .map(registry::RegistrySummary::to_value)
                    .collect(),
            );
        }
        out
    }

    fn describe(&self, query: &str) -> Result<Value, Failure> {
        let wanted = normalize(query);
        if let Some(widget) = self.index.iter().find(|w| normalize(w.name) == wanted) {
            return Ok(json!({ "widget": self.widget(widget) }));
        }
        if let Some(widget) = self
            .registries
            .widgets
            .iter()
            .find(|w| normalize(&w.name) == wanted)
        {
            return Ok(json!({ "widget": widget.describe_value() }));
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
        found.extend(self.registries.widgets.iter().filter_map(|widget| {
            let described = || {
                if wanted.len() <= 3 {
                    return None;
                }
                let in_desc = normalize(&widget.description).contains(wanted);
                let in_tags = widget
                    .tags
                    .iter()
                    .any(|tag| normalize(tag).contains(wanted));
                let in_crate = widget
                    .crate_name
                    .as_deref()
                    .is_some_and(|name| normalize(name).contains(wanted));
                (in_desc || in_tags || in_crate).then_some((2, 0))
            };
            Some((rank(&widget.name).or_else(described)?, widget.name.as_str()))
        }));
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

fn matches_filter(row: &Value, filter: &ListFilter) -> bool {
    let is_registry = str(&row["origin"]) == "registry";
    if let Some(source) = filter.source {
        let wanted_registry = source == SourceFilter::Registry;
        if is_registry != wanted_registry {
            return false;
        }
    }
    if let Some(category) = &filter.category {
        let row_cat = str(&row["category"]);
        let needle_lower = category.to_lowercase();
        let needle_norm = normalize(category);
        let matched = row_cat.to_lowercase().contains(&needle_lower)
            || (!needle_norm.is_empty() && normalize(row_cat).contains(&needle_norm));
        if !matched {
            return false;
        }
    }
    if let Some(feature) = &filter.feature {
        let matched = row["features"].as_array().is_some_and(|features| {
            features
                .iter()
                .filter_map(Value::as_str)
                .any(|item| item.eq_ignore_ascii_case(feature))
        });
        if !matched {
            return false;
        }
    }
    if let Some(query) = &filter.search
        && !matches_search(row, query)
    {
        return false;
    }
    true
}

fn matches_search(row: &Value, query: &str) -> bool {
    let name = str(&row["name"]);
    let norm_name = normalize(name);
    let norm_query = normalize(query);
    if !norm_query.is_empty() && norm_name.contains(&norm_query) {
        return true;
    }
    let haystack = search_haystack(row);
    query.split_whitespace().all(|term| {
        let lower = term.to_lowercase();
        let norm = normalize(term);
        haystack.contains(&lower) || (!norm.is_empty() && norm_name.contains(&norm))
    })
}

fn search_haystack(row: &Value) -> String {
    let mut parts = vec![
        str(&row["name"]),
        str(&row["category"]),
        str(&row["description"]),
        str(&row["crate"]),
        str(&row["registry"]),
    ];
    for list_key in ["features", "tags"] {
        if let Some(items) = row[list_key].as_array() {
            parts.extend(items.iter().filter_map(Value::as_str));
        }
    }
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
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

pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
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
