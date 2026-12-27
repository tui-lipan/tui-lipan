//! Strict offline JSON catalog loader for third-party and team widgets.
//!
//! Registries are opt-in data-only files (`tui-lipan.widget-registry/1`).
//! This module never installs crates, fetches URLs, executes commands, or
//! scans directories.

use super::{Failure, normalize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

pub(super) const REGISTRY_SCHEMA: &str = "tui-lipan.widget-registry/1";
pub(super) const MAX_REGISTRIES: usize = 16;
pub(super) const MAX_REGISTRY_BYTES: u64 = 2 * 1024 * 1024;
pub(super) const MAX_REGISTRY_WIDGETS: usize = 1_000;

const MAX_IDENT_LEN: usize = 128;
const MAX_SHORT_TEXT: usize = 512;
const MAX_LONG_TEXT: usize = 16 * 1024;
const MAX_LIST_ITEMS: usize = 32;
const MAX_MEMBERS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceSpan {
    pub(crate) start_line: u32,
    pub(crate) start_char: u32,
    pub(crate) end_line: u32,
    pub(crate) end_char: u32,
}

#[derive(Default)]
pub(crate) struct LoadedRegistries {
    pub(crate) summaries: Vec<RegistrySummary>,
    pub(crate) widgets: Vec<RegistryWidget>,
}

pub(crate) struct RegistrySummary {
    pub(crate) path: String,
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) widget_count: usize,
}

pub(crate) struct RegistryWidget {
    pub(crate) name: String,
    pub(crate) category: String,
    pub(crate) description: String,
    pub(crate) import: String,
    pub(crate) crate_name: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) features: Vec<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) compatibility: Option<Compatibility>,
    pub(crate) docs: Option<String>,
    pub(crate) docs_url: Option<String>,
    pub(crate) repository: Option<String>,
    pub(crate) properties: Vec<RegistryMember>,
    pub(crate) callbacks: Vec<RegistryMember>,
    pub(crate) example: Option<String>,
    pub(crate) registry_name: Option<String>,
    pub(crate) registry_path: String,
    pub(crate) canonical_path: Option<PathBuf>,
    pub(crate) name_span: Option<SourceSpan>,
}

pub(crate) struct Compatibility {
    pub(crate) tui_lipan: Option<String>,
    pub(crate) rust: Option<String>,
    pub(crate) platforms: Vec<String>,
    pub(crate) notes: Option<String>,
}

pub(crate) struct RegistryMember {
    pub(crate) name: String,
    pub(crate) kind: Option<String>,
    pub(crate) default: Option<String>,
    pub(crate) payload: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) features: Vec<String>,
    pub(crate) name_span: Option<SourceSpan>,
}

impl RegistrySummary {
    pub(super) fn to_value(&self) -> Value {
        let mut out = json!({
            "path": self.path,
            "widget_count": self.widget_count,
        });
        if let Some(name) = &self.name {
            out["name"] = json!(name);
        }
        if let Some(description) = &self.description {
            out["description"] = json!(description);
        }
        out
    }
}

impl Compatibility {
    fn to_value(&self) -> Value {
        let mut out = Map::new();
        if let Some(tui_lipan) = &self.tui_lipan {
            out.insert("tui_lipan".into(), json!(tui_lipan));
        }
        if let Some(rust) = &self.rust {
            out.insert("rust".into(), json!(rust));
        }
        if !self.platforms.is_empty() {
            out.insert("platforms".into(), json!(self.platforms));
        }
        if let Some(notes) = &self.notes {
            out.insert("notes".into(), json!(notes));
        }
        Value::Object(out)
    }
}

impl RegistryMember {
    fn to_value(&self) -> Value {
        let mut out = Map::new();
        out.insert("name".into(), json!(self.name));
        if let Some(kind) = &self.kind {
            out.insert("type".into(), json!(kind));
        }
        if let Some(default) = &self.default {
            out.insert("default".into(), json!(default));
        }
        if let Some(payload) = &self.payload {
            out.insert("payload".into(), json!(payload));
        }
        if let Some(description) = &self.description {
            out.insert("description".into(), json!(description));
        }
        if !self.features.is_empty() {
            out.insert("features".into(), json!(self.features));
        }
        Value::Object(out)
    }
}

impl RegistryWidget {
    pub(super) fn list_row(&self) -> Value {
        let mut out = json!({
            "name": self.name,
            "category": self.category,
            "description": self.description,
            "origin": "registry",
            "registry_path": self.registry_path,
        });
        if let Some(registry) = &self.registry_name {
            out["registry"] = json!(registry);
        }
        if let Some(crate_name) = &self.crate_name {
            out["crate"] = json!(crate_name);
        }
        if let Some(version) = &self.version {
            out["version"] = json!(version);
        }
        if !self.features.is_empty() {
            out["features"] = json!(self.features);
        }
        if !self.tags.is_empty() {
            out["tags"] = json!(self.tags);
        }
        if let Some(compat) = &self.compatibility {
            out["compatibility"] = compat.to_value();
        }
        out
    }

    pub(super) fn describe_value(&self) -> Value {
        let mut out = self.list_row();
        out["import"] = json!(self.import);
        if let Some(docs) = &self.docs {
            out["docs"] = json!(docs);
        }
        if let Some(docs_url) = &self.docs_url {
            out["docs_url"] = json!(docs_url);
        }
        if let Some(repository) = &self.repository {
            out["repository"] = json!(repository);
        }
        if !self.properties.is_empty() {
            out["properties"] = Value::Array(
                self.properties
                    .iter()
                    .map(RegistryMember::to_value)
                    .collect(),
            );
        }
        if !self.callbacks.is_empty() {
            out["callbacks"] = Value::Array(
                self.callbacks
                    .iter()
                    .map(RegistryMember::to_value)
                    .collect(),
            );
        }
        if let Some(example) = &self.example {
            out["example"] = json!(example);
        }
        out
    }
}

/// Load and validate all explicitly requested registry files against the
/// built-in widget and companion type namespaces. Set `include_spans` only when
/// LSP go-to-definition spans are needed.
pub(super) fn load_all(
    paths: &[PathBuf],
    builtin_widgets: &HashMap<String, &'static str>,
    builtin_types: &HashMap<String, String>,
    include_spans: bool,
) -> Result<LoadedRegistries, Failure> {
    if paths.len() > MAX_REGISTRIES {
        return Err(invalid(format!(
            "too many --registry files (maximum {MAX_REGISTRIES})"
        )));
    }
    let mut loaded = LoadedRegistries::default();
    let mut seen: HashMap<String, (String, String)> = HashMap::new();

    for path in paths {
        let label = validate_path_label(path)?;
        let (source_text, raw) = read_registry_file(path, &label)?;
        let canonical = include_spans.then(|| fs::canonicalize(path).ok()).flatten();
        let (summary, widgets) = parse_manifest(
            &raw,
            include_spans.then_some(source_text.as_str()),
            canonical.as_deref(),
            &label,
        )?;
        if loaded.widgets.len() + widgets.len() > MAX_REGISTRY_WIDGETS {
            return Err(invalid(format!(
                "{label}: total registry widgets exceed maximum of {MAX_REGISTRY_WIDGETS}"
            )));
        }
        for widget in widgets {
            check_unique(
                &widget.name,
                &label,
                builtin_widgets,
                builtin_types,
                &mut seen,
            )?;
            loaded.widgets.push(widget);
        }
        loaded.summaries.push(summary);
    }

    Ok(loaded)
}

fn validate_path_label(path: &Path) -> Result<String, Failure> {
    let label = path.to_string_lossy().into_owned();
    if let Some(ch) = find_disallowed_char(&label, TextMode::SingleLine) {
        return Err(invalid(format!(
            "registry path contains a disallowed control or terminal escape character (U+{:04X})",
            ch as u32
        )));
    }
    Ok(label)
}

fn read_registry_file(path: &Path, label: &str) -> Result<(String, Value), Failure> {
    let meta = fs::metadata(path)
        .map_err(|err| invalid(format!("{label}: cannot open registry file: {err}")))?;
    if meta.is_dir() {
        return Err(invalid(format!(
            "{label}: expected a JSON registry file, found a directory (directory scanning is not supported)"
        )));
    }
    if !meta.is_file() {
        return Err(invalid(format!("{label}: expected a regular JSON file")));
    }
    let file = File::open(path)
        .map_err(|err| invalid(format!("{label}: cannot open registry file: {err}")))?;
    let mut bytes = Vec::new();
    file.take(MAX_REGISTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| invalid(format!("{label}: cannot read registry file: {err}")))?;
    if bytes.len() as u64 > MAX_REGISTRY_BYTES {
        return Err(invalid(format!(
            "{label}: registry exceeds the {} MiB limit",
            MAX_REGISTRY_BYTES / (1024 * 1024)
        )));
    }
    let text = String::from_utf8(bytes)
        .map_err(|err| invalid(format!("{label}: registry file is not valid UTF-8: {err}")))?;
    let value = serde_json::from_str(&text)
        .map_err(|err| invalid(format!("{label}: invalid JSON: {err}")))?;
    Ok((text, value))
}

fn parse_manifest(
    value: &Value,
    source_text: Option<&str>,
    canonical_path: Option<&Path>,
    label: &str,
) -> Result<(RegistrySummary, Vec<RegistryWidget>), Failure> {
    let obj = value.as_object().ok_or_else(|| {
        invalid(format!(
            "{label}: expected a JSON object with \"schema\": {REGISTRY_SCHEMA:?}"
        ))
    })?;
    reject_unknown_keys(obj, &["schema", "name", "description", "widgets"], label)?;

    match obj.get("schema").and_then(Value::as_str) {
        Some(REGISTRY_SCHEMA) => {}
        Some(other) => {
            if let Some(ch) = find_disallowed_char(other, TextMode::SingleLine) {
                return Err(invalid(format!(
                    "{label}: \"schema\" contains a disallowed control or terminal escape character (U+{:04X})",
                    ch as u32
                )));
            }
            return Err(invalid(format!(
                "{label}: unsupported registry schema {other:?}; expected {REGISTRY_SCHEMA:?}"
            )));
        }
        None => {
            return Err(invalid(format!(
                "{label}: missing \"schema\": {REGISTRY_SCHEMA:?}"
            )));
        }
    }

    let registry_name = optional_text(obj, "name", label, TextMode::SingleLine, MAX_IDENT_LEN)?;
    let description = optional_text(
        obj,
        "description",
        label,
        TextMode::SingleLine,
        MAX_SHORT_TEXT,
    )?;

    let entries = obj
        .get("widgets")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid(format!("{label}: \"widgets\" must be an array")))?;
    if entries.len() > MAX_REGISTRY_WIDGETS {
        return Err(invalid(format!(
            "{label}: \"widgets\" exceeds maximum of {MAX_REGISTRY_WIDGETS} entries"
        )));
    }

    let spans = source_text.map(index_widget_spans).unwrap_or_default();
    let mut widgets = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        let ctx = format!("{label}: widgets[{idx}]");
        let widget_spans = spans.get(idx);
        widgets.push(parse_widget(
            entry,
            &ctx,
            registry_name.as_deref(),
            label,
            canonical_path,
            widget_spans,
        )?);
    }

    let summary = RegistrySummary {
        path: label.to_owned(),
        name: registry_name,
        description,
        widget_count: widgets.len(),
    };
    Ok((summary, widgets))
}

fn parse_widget(
    value: &Value,
    ctx: &str,
    registry_name: Option<&str>,
    registry_path: &str,
    canonical_path: Option<&Path>,
    spans: Option<&WidgetSpans>,
) -> Result<RegistryWidget, Failure> {
    const ALLOWED: &[&str] = &[
        "name",
        "category",
        "description",
        "import",
        "crate",
        "version",
        "features",
        "tags",
        "compatibility",
        "docs",
        "docs_url",
        "repository",
        "properties",
        "callbacks",
        "example",
    ];
    let obj = value
        .as_object()
        .ok_or_else(|| invalid(format!("{ctx}: widget entry must be a JSON object")))?;
    reject_unknown_keys(obj, ALLOWED, ctx)?;

    let name = required_text(obj, "name", ctx, TextMode::SingleLine, MAX_IDENT_LEN)?;
    validate_widget_name(&name, ctx)?;
    let category = required_text(obj, "category", ctx, TextMode::SingleLine, MAX_IDENT_LEN)?;
    let description = required_text(
        obj,
        "description",
        ctx,
        TextMode::SingleLine,
        MAX_SHORT_TEXT,
    )?;
    let import = required_text(obj, "import", ctx, TextMode::SingleLine, 256)?;
    validate_import_path(&import, &name, ctx)?;

    let crate_name = optional_text(obj, "crate", ctx, TextMode::SingleLine, MAX_IDENT_LEN)?;
    if let Some(crate_name) = &crate_name {
        validate_crate_name(crate_name, ctx)?;
    }
    let version = optional_text(obj, "version", ctx, TextMode::SingleLine, 64)?;
    if let Some(version) = &version
        && version.chars().any(char::is_whitespace)
    {
        return Err(invalid(format!(
            "{ctx}: \"version\" must not contain spaces"
        )));
    }

    let features = optional_string_list(obj, "features", ctx, MAX_LIST_ITEMS, 64, true)?;
    let tags = optional_string_list(obj, "tags", ctx, MAX_LIST_ITEMS, 64, false)?;
    let compatibility = match obj.get("compatibility") {
        None => None,
        Some(compat) => Some(parse_compatibility(
            compat,
            &format!("{ctx}.compatibility"),
        )?),
    };
    let docs = optional_text(obj, "docs", ctx, TextMode::MultilineDocs, MAX_LONG_TEXT)?;
    let docs_url = optional_url(obj, "docs_url", ctx)?;
    let repository = optional_url(obj, "repository", ctx)?;
    let properties = parse_members(
        obj.get("properties"),
        &format!("{ctx}.properties"),
        false,
        spans.map(|s| s.properties.as_slice()),
    )?;
    let callbacks = parse_members(
        obj.get("callbacks"),
        &format!("{ctx}.callbacks"),
        true,
        spans.map(|s| s.callbacks.as_slice()),
    )?;
    let example = optional_text(obj, "example", ctx, TextMode::MultilineCode, MAX_LONG_TEXT)?;

    Ok(RegistryWidget {
        name,
        category,
        description,
        import,
        crate_name,
        version,
        features,
        tags,
        compatibility,
        docs,
        docs_url,
        repository,
        properties,
        callbacks,
        example,
        registry_name: registry_name.map(str::to_owned),
        registry_path: registry_path.to_owned(),
        canonical_path: canonical_path.map(Path::to_path_buf),
        name_span: spans.and_then(|s| s.name),
    })
}

fn parse_compatibility(value: &Value, ctx: &str) -> Result<Compatibility, Failure> {
    let obj = value
        .as_object()
        .ok_or_else(|| invalid(format!("{ctx}: must be a JSON object")))?;
    reject_unknown_keys(obj, &["tui_lipan", "rust", "platforms", "notes"], ctx)?;

    let tui_lipan = optional_text(obj, "tui_lipan", ctx, TextMode::SingleLine, MAX_IDENT_LEN)?;
    let rust = optional_text(obj, "rust", ctx, TextMode::SingleLine, 64)?;
    let platforms = optional_string_list(obj, "platforms", ctx, 16, 32, false)?;
    let notes = optional_text(obj, "notes", ctx, TextMode::MultilineDocs, 2048)?;

    if tui_lipan.is_none() && rust.is_none() && platforms.is_empty() && notes.is_none() {
        return Err(invalid(format!(
            "{ctx}: must include at least one of \"tui_lipan\", \"rust\", \"platforms\", or \"notes\""
        )));
    }
    Ok(Compatibility {
        tui_lipan,
        rust,
        platforms,
        notes,
    })
}

fn parse_members(
    value: Option<&Value>,
    ctx: &str,
    allow_payload: bool,
    member_spans: Option<&[Option<SourceSpan>]>,
) -> Result<Vec<RegistryMember>, Failure> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let list = value
        .as_array()
        .ok_or_else(|| invalid(format!("{ctx}: must be an array")))?;
    if list.len() > MAX_MEMBERS {
        return Err(invalid(format!(
            "{ctx}: exceeds maximum of {MAX_MEMBERS} entries"
        )));
    }
    let allowed: &[&str] = if allow_payload {
        &[
            "name",
            "payload",
            "type",
            "default",
            "description",
            "features",
        ]
    } else {
        &["name", "type", "default", "description", "features"]
    };

    let mut seen = HashSet::new();
    let mut members = Vec::with_capacity(list.len());
    for (idx, item) in list.iter().enumerate() {
        let item_ctx = format!("{ctx}[{idx}]");
        let obj = item
            .as_object()
            .ok_or_else(|| invalid(format!("{item_ctx}: entry must be a JSON object")))?;
        reject_unknown_keys(obj, allowed, &item_ctx)?;

        let name = required_text(obj, "name", &item_ctx, TextMode::SingleLine, MAX_IDENT_LEN)?;
        if !is_rust_ident(&name) {
            return Err(invalid(format!(
                "{item_ctx}: \"name\" must be a valid Rust identifier"
            )));
        }
        if !seen.insert(name.clone()) {
            return Err(conflict(format!(
                "{item_ctx}: duplicate member name {name:?}"
            )));
        }
        let kind = optional_text(obj, "type", &item_ctx, TextMode::SingleLine, 256)?;
        let default = optional_text(obj, "default", &item_ctx, TextMode::SingleLine, 256)?;
        let payload = if allow_payload {
            optional_text(obj, "payload", &item_ctx, TextMode::SingleLine, 256)?
        } else {
            None
        };
        let description = optional_text(
            obj,
            "description",
            &item_ctx,
            TextMode::SingleLine,
            MAX_SHORT_TEXT,
        )?;
        let features = optional_string_list(obj, "features", &item_ctx, MAX_LIST_ITEMS, 64, true)?;

        members.push(RegistryMember {
            name,
            kind,
            default,
            payload,
            description,
            features,
            name_span: member_spans.and_then(|s| s.get(idx).copied().flatten()),
        });
    }
    Ok(members)
}

fn check_unique(
    name: &str,
    label: &str,
    builtin_widgets: &HashMap<String, &'static str>,
    builtin_types: &HashMap<String, String>,
    seen: &mut HashMap<String, (String, String)>,
) -> Result<(), Failure> {
    let key = normalize(name);
    if let Some(builtin) = builtin_widgets.get(&key) {
        return Err(conflict(format!(
            "{label}: widget {name:?} shadows built-in widget {builtin:?}"
        )));
    }
    if let Some(builtin_type) = builtin_types.get(&key) {
        return Err(conflict(format!(
            "{label}: widget {name:?} shadows built-in type {builtin_type:?}"
        )));
    }
    if let Some((existing, source)) = seen.get(&key) {
        return Err(conflict(format!(
            "{label}: ambiguous widget {name:?} collides with {existing:?} from {source}"
        )));
    }
    seen.insert(key, (name.to_owned(), label.to_owned()));
    Ok(())
}

fn reject_unknown_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    ctx: &str,
) -> Result<(), Failure> {
    for key in obj.keys() {
        if let Some(ch) = find_disallowed_char(key, TextMode::SingleLine) {
            return Err(invalid(format!(
                "{ctx}: field name contains a disallowed control or terminal escape character (U+{:04X})",
                ch as u32
            )));
        }
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(format!(
                "{ctx}: unknown field {key:?}; widget registries are strict data-only manifests"
            )));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum TextMode {
    SingleLine,
    MultilineDocs,
    MultilineCode,
}

fn required_text(
    obj: &Map<String, Value>,
    field: &str,
    ctx: &str,
    mode: TextMode,
    max_len: usize,
) -> Result<String, Failure> {
    optional_text(obj, field, ctx, mode, max_len)?
        .ok_or_else(|| invalid(format!("{ctx}: missing required string {field:?}")))
}

fn optional_text(
    obj: &Map<String, Value>,
    field: &str,
    ctx: &str,
    mode: TextMode,
    max_len: usize,
) -> Result<Option<String>, Failure> {
    let Some(value) = obj.get(field) else {
        return Ok(None);
    };
    let text = value
        .as_str()
        .ok_or_else(|| invalid(format!("{ctx}: {field:?} must be a string")))?;
    validate_text(text, &format!("{ctx}: {field:?}"), mode, max_len)?;
    let trimmed = match mode {
        TextMode::MultilineCode => text.trim_end_matches('\n'),
        _ => text.trim(),
    };
    if trimmed.trim().is_empty() {
        return Err(invalid(format!("{ctx}: {field:?} must not be empty")));
    }
    Ok(Some(trimmed.to_owned()))
}

fn optional_url(
    obj: &Map<String, Value>,
    field: &str,
    ctx: &str,
) -> Result<Option<String>, Failure> {
    let Some(url) = optional_text(obj, field, ctx, TextMode::SingleLine, MAX_SHORT_TEXT)? else {
        return Ok(None);
    };
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    if rest.is_none_or(|host| host.is_empty() || host.starts_with('/'))
        || url.chars().any(char::is_whitespace)
    {
        return Err(invalid(format!(
            "{ctx}: {field:?} must be an http:// or https:// URL without spaces"
        )));
    }
    Ok(Some(url))
}

fn optional_string_list(
    obj: &Map<String, Value>,
    field: &str,
    ctx: &str,
    max_items: usize,
    max_len: usize,
    feature_syntax: bool,
) -> Result<Vec<String>, Failure> {
    let Some(value) = obj.get(field) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| invalid(format!("{ctx}: {field:?} must be an array of strings")))?;
    if items.len() > max_items {
        return Err(invalid(format!(
            "{ctx}: {field:?} exceeds maximum of {max_items} items"
        )));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let item_ctx = format!("{ctx}: {field}[{idx}]");
        let text = item
            .as_str()
            .ok_or_else(|| invalid(format!("{item_ctx} must be a string")))?;
        validate_text(text, &item_ctx, TextMode::SingleLine, max_len)?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(invalid(format!("{item_ctx} must not be empty")));
        }
        if feature_syntax
            && !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+'))
        {
            return Err(invalid(format!(
                "{item_ctx} contains invalid Cargo feature characters"
            )));
        }
        if !seen.insert(trimmed.to_ascii_lowercase()) {
            return Err(conflict(format!(
                "{ctx}: duplicate entry {trimmed:?} in {field:?}"
            )));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn validate_widget_name(name: &str, ctx: &str) -> Result<(), Failure> {
    let mut chars = name.chars();
    let valid = chars.next().is_some_and(|first| first.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err(invalid(format!(
            "{ctx}: \"name\" must be an ASCII PascalCase Rust type identifier"
        )));
    }
    Ok(())
}

fn validate_crate_name(name: &str, ctx: &str) -> Result<(), Failure> {
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(invalid(format!(
            "{ctx}: \"crate\" must be a valid Cargo package name"
        )));
    }
    Ok(())
}

fn validate_import_path(import: &str, widget_name: &str, ctx: &str) -> Result<(), Failure> {
    let segments: Vec<_> = import.split("::").collect();
    if segments.len() < 2 || !segments.iter().all(|seg| is_rust_ident(seg)) {
        return Err(invalid(format!(
            "{ctx}: \"import\" must be a qualified Rust path such as \"my_widgets::{widget_name}\""
        )));
    }
    if matches!(segments[0], "tui_lipan" | "crate" | "self" | "super") {
        return Err(conflict(format!(
            "{ctx}: \"import\" cannot use reserved root {:?}",
            segments[0]
        )));
    }
    if segments.last() != Some(&widget_name) {
        return Err(invalid(format!(
            "{ctx}: \"import\" must end with widget name {widget_name:?}"
        )));
    }
    Ok(())
}

fn is_rust_ident(ident: &str) -> bool {
    let mut chars = ident.chars();
    ident != "_"
        && chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn validate_text(text: &str, ctx: &str, mode: TextMode, max_len: usize) -> Result<(), Failure> {
    if text.len() > max_len {
        return Err(invalid(format!(
            "{ctx} exceeds maximum length of {max_len} bytes"
        )));
    }
    if let Some(ch) = find_disallowed_char(text, mode) {
        return Err(invalid(format!(
            "{ctx} contains a disallowed control or terminal escape character (U+{:04X})",
            ch as u32
        )));
    }
    Ok(())
}

fn find_disallowed_char(text: &str, mode: TextMode) -> Option<char> {
    text.chars().find(|&ch| {
        if is_bidi_control(ch) {
            return true;
        }
        if !ch.is_control() {
            return false;
        }
        match mode {
            TextMode::SingleLine => true,
            TextMode::MultilineDocs => ch != '\n',
            TextMode::MultilineCode => ch != '\n' && ch != '\t',
        }
    })
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn invalid(message: String) -> Failure {
    Failure {
        code: "invalid_registry",
        message,
        suggestions: Vec::new(),
    }
}

fn conflict(message: String) -> Failure {
    Failure {
        code: "registry_conflict",
        message,
        suggestions: Vec::new(),
    }
}

#[derive(Default)]
struct WidgetSpans {
    name: Option<SourceSpan>,
    properties: Vec<Option<SourceSpan>>,
    callbacks: Vec<Option<SourceSpan>>,
}

/// Locate the UTF-16 LSP spans of each widget's `"name"` and member `"name"`
/// values inside an already-validated JSON manifest.
fn index_widget_spans(source: &str) -> Vec<WidgetSpans> {
    let mut scanner = JsonSpanScanner::new(source);
    scanner.read_manifest()
}

struct JsonSpanScanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    /// Incremental UTF-16 cursor advanced monotonically so span indexing is strictly O(N).
    cursor_byte: usize,
    cursor_line: u32,
    cursor_col: u32,
}

impl<'a> JsonSpanScanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
            cursor_byte: 0,
            cursor_line: 0,
            cursor_col: 0,
        }
    }

    fn position_at(&mut self, offset: usize) -> (u32, u32) {
        let offset = offset.min(self.text.len());
        debug_assert!(offset >= self.cursor_byte);
        let mut slice = &self.text[self.cursor_byte..offset];
        // Handle a `\r\n` split across consecutive calls.
        if self.cursor_byte > 0
            && self.bytes[self.cursor_byte - 1] == b'\r'
            && let Some(rest) = slice.strip_prefix('\n')
        {
            slice = rest;
        }
        let mut chars = slice.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                self.cursor_line += 1;
                self.cursor_col = 0;
            } else if ch == '\n' {
                self.cursor_line += 1;
                self.cursor_col = 0;
            } else {
                self.cursor_col += ch.len_utf16() as u32;
            }
        }
        self.cursor_byte = offset;
        (self.cursor_line, self.cursor_col)
    }

    fn span(&mut self, start: usize, end: usize) -> SourceSpan {
        let (start_line, start_char) = self.position_at(start);
        let (end_line, end_char) = self.position_at(end);
        SourceSpan {
            start_line,
            start_char,
            end_line,
            end_char,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn consume(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Read a JSON string literal, returning `(decoded_content_range, full_slice_start..end)`.
    fn read_string(&mut self) -> Option<(usize, usize)> {
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            return None;
        }
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => self.pos = (self.pos + 2).min(self.bytes.len()),
                b'"' => {
                    self.pos += 1;
                    return Some((start, self.pos));
                }
                _ => self.pos += 1,
            }
        }
        None
    }

    fn decode_string(&self, range: (usize, usize)) -> Option<String> {
        serde_json::from_str(&self.text[range.0..range.1]).ok()
    }

    fn skip_value(&mut self) {
        let Some(ch) = self.peek() else {
            return;
        };
        match ch {
            b'"' => {
                let _ = self.read_string();
            }
            b'{' => {
                self.pos += 1;
                if self.consume(b'}') {
                    return;
                }
                loop {
                    if self.read_string().is_none() || !self.consume(b':') {
                        return;
                    }
                    self.skip_value();
                    if self.consume(b',') {
                        continue;
                    }
                    let _ = self.consume(b'}');
                    return;
                }
            }
            b'[' => {
                self.pos += 1;
                if self.consume(b']') {
                    return;
                }
                loop {
                    self.skip_value();
                    if self.consume(b',') {
                        continue;
                    }
                    let _ = self.consume(b']');
                    return;
                }
            }
            _ => {
                while self.pos < self.bytes.len()
                    && !matches!(
                        self.bytes[self.pos],
                        b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n'
                    )
                {
                    self.pos += 1;
                }
            }
        }
    }

    fn read_manifest(&mut self) -> Vec<WidgetSpans> {
        if !self.consume(b'{') {
            return Vec::new();
        }
        if self.consume(b'}') {
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Some(key_range) = self.read_string() {
            let key = self.decode_string(key_range);
            if !self.consume(b':') {
                break;
            }
            if key.as_deref() == Some("widgets") {
                out = self.read_widgets_array();
            } else {
                self.skip_value();
            }
            if !self.consume(b',') {
                let _ = self.consume(b'}');
                break;
            }
        }
        out
    }

    fn read_widgets_array(&mut self) -> Vec<WidgetSpans> {
        if !self.consume(b'[') {
            self.skip_value();
            return Vec::new();
        }
        if self.consume(b']') {
            return Vec::new();
        }
        let mut out = Vec::new();
        loop {
            out.push(self.read_widget_object());
            if !self.consume(b',') {
                let _ = self.consume(b']');
                break;
            }
        }
        out
    }

    fn read_widget_object(&mut self) -> WidgetSpans {
        let mut spans = WidgetSpans::default();
        if !self.consume(b'{') {
            self.skip_value();
            return spans;
        }
        let obj_start = self.pos.saturating_sub(1);
        let obj_fallback = self.span(obj_start, self.pos);
        if self.consume(b'}') {
            spans.name = Some(obj_fallback);
            return spans;
        }
        while let Some(key_range) = self.read_string() {
            let key = self.decode_string(key_range);
            if !self.consume(b':') {
                break;
            }
            match key.as_deref() {
                Some("name") => {
                    if let Some((start, end)) = self.read_string() {
                        // Point inside the quotes for clean editor highlighting.
                        let inner_start = (start + 1).min(end);
                        let inner_end = end.saturating_sub(1).max(inner_start);
                        spans.name = Some(self.span(inner_start, inner_end));
                    } else {
                        self.skip_value();
                    }
                }
                Some("properties") => spans.properties = self.read_members_array(),
                Some("callbacks") => spans.callbacks = self.read_members_array(),
                _ => self.skip_value(),
            }
            if !self.consume(b',') {
                let _ = self.consume(b'}');
                break;
            }
        }
        if spans.name.is_none() {
            spans.name = Some(obj_fallback);
        }
        spans
    }

    fn read_members_array(&mut self) -> Vec<Option<SourceSpan>> {
        if !self.consume(b'[') {
            self.skip_value();
            return Vec::new();
        }
        if self.consume(b']') {
            return Vec::new();
        }
        let mut out = Vec::new();
        loop {
            out.push(self.read_member_object());
            if !self.consume(b',') {
                let _ = self.consume(b']');
                break;
            }
        }
        out
    }

    fn read_member_object(&mut self) -> Option<SourceSpan> {
        if !self.consume(b'{') {
            self.skip_value();
            return None;
        }
        let obj_start = self.pos.saturating_sub(1);
        let obj_fallback = self.span(obj_start, self.pos);
        if self.consume(b'}') {
            return Some(obj_fallback);
        }
        let mut name_span = None;
        while let Some(key_range) = self.read_string() {
            let key = self.decode_string(key_range);
            if !self.consume(b':') {
                break;
            }
            if key.as_deref() == Some("name") {
                if let Some((start, end)) = self.read_string() {
                    let inner_start = (start + 1).min(end);
                    let inner_end = end.saturating_sub(1).max(inner_start);
                    name_span = Some(self.span(inner_start, inner_end));
                } else {
                    self.skip_value();
                }
            } else {
                self.skip_value();
            }
            if !self.consume(b',') {
                let _ = self.consume(b'}');
                break;
            }
        }
        name_span.or(Some(obj_fallback))
    }
}
