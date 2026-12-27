//! Go-to-definition (`textDocument/definition`) for `rsx!` widgets and properties.
//!
//! Resolution order:
//! 1. Registry widgets and members -> exact location in the local `--registry` JSON file.
//! 2. Built-in widgets and members -> real local framework source when a workspace root
//!    or open document sits inside a `tui-lipan` source tree.
//! 3. Built-in fallback -> bundled offline Markdown documentation materialized into a
//!    server-owned temporary directory (never touching user directories or emitting bogus URIs).

use super::catalog::{Catalog, Node, NodeOrigin, Property, PropertyDefTarget};
use super::position;
use super::scan::{self, Symbol};
use crate::guide;
use crate::widgets::registry::SourceSpan;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const MAX_SOURCE_READ_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ANCESTOR_STEPS: usize = 8;

/// Lazily created session-private directory for offline built-in reference docs.
#[derive(Default)]
pub struct BuiltinDocCache {
    dir: Option<TempDir>,
    files: HashMap<String, (PathBuf, String)>,
}

impl BuiltinDocCache {
    fn get_or_write(
        &mut self,
        key: &str,
        content: impl FnOnce() -> String,
    ) -> Option<(PathBuf, String)> {
        if let Some(cached) = self.files.get(key)
            && cached.0.is_file()
        {
            return Some(cached.clone());
        }
        if self.dir.is_none() {
            self.dir = TempDir::with_prefix("lipan-lsp-docs-").ok();
        }
        let dir = self.dir.as_ref()?;
        let safe_name: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = dir.path().join(format!("{safe_name}.md"));
        let text = content();
        fs::write(&path, &text).ok()?;
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        self.files
            .insert(key.to_owned(), (canonical.clone(), text.clone()));
        Some((canonical, text))
    }
}

pub fn resolve(
    text: &str,
    offset: usize,
    doc_uri: &str,
    catalog: &Catalog,
    workspace_roots: &[PathBuf],
    doc_cache: &mut BuiltinDocCache,
) -> Option<Value> {
    let is_node =
        |qualifier: Option<&str>, name: &str| catalog.resolve_node(qualifier, name).is_some();
    let (_, symbol) = scan::symbol_at(text, offset, &is_node)?;
    let roots = candidate_roots(workspace_roots, doc_uri);

    match symbol {
        Symbol::Node(node_ref) => {
            let node = catalog.resolve_node(node_ref.qualifier, node_ref.name)?;
            resolve_node(node_ref.name, node, &roots, doc_cache)
        }
        Symbol::Property {
            node: node_ref,
            name: prop_name,
        } => {
            let node = catalog.resolve_node(node_ref.qualifier, node_ref.name)?;
            let prop = node.properties.get(prop_name)?;
            resolve_property(
                node_ref.name,
                node,
                prop_name,
                prop,
                catalog,
                &roots,
                doc_cache,
            )
        }
    }
}

fn resolve_node(
    name: &str,
    node: &Node,
    roots: &[PathBuf],
    doc_cache: &mut BuiltinDocCache,
) -> Option<Value> {
    match &node.origin {
        NodeOrigin::Registry {
            canonical_path,
            span,
            ..
        } => {
            let path = canonical_path.as_deref()?;
            registry_location(path, *span)
        }
        NodeOrigin::BuiltIn { source, guide } => {
            if let Some(loc) = find_builtin_struct_source(roots, source, name) {
                return Some(loc);
            }
            if let Some(link) = guide.as_deref()
                && let Some(loc) = find_local_guide_section(roots, link, None)
            {
                return Some(loc);
            }
            builtin_doc_location(doc_cache, name, node, None)
        }
    }
}

fn resolve_property(
    node_name: &str,
    node: &Node,
    prop_name: &str,
    prop: &Property,
    catalog: &Catalog,
    roots: &[PathBuf],
    doc_cache: &mut BuiltinDocCache,
) -> Option<Value> {
    match &prop.def_target {
        PropertyDefTarget::RegistryMember(span) => {
            let NodeOrigin::Registry {
                canonical_path,
                span: widget_span,
                ..
            } = &node.origin
            else {
                return None;
            };
            let path = canonical_path.as_deref()?;
            registry_location(path, span.or(*widget_span))
        }
        PropertyDefTarget::BuiltInElementMethod(method_name) => {
            if let Some(loc) =
                find_element_method_source(roots, catalog.element_source(), method_name)
            {
                return Some(loc);
            }
            builtin_element_doc_location(doc_cache, prop_name, prop)
        }
        PropertyDefTarget::BuiltInMethod(method_name) => {
            let NodeOrigin::BuiltIn { source, guide } = &node.origin else {
                return None;
            };
            if let Some(loc) = find_builtin_method_source(roots, source, node_name, method_name) {
                return Some(loc);
            }
            if let Some(link) = guide.as_deref()
                && let Some(loc) = find_local_guide_section(roots, link, Some(prop_name))
            {
                return Some(loc);
            }
            builtin_doc_location(doc_cache, node_name, node, Some(prop_name))
        }
    }
}

fn registry_location(path: &Path, span: Option<SourceSpan>) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let uri = path_to_file_uri(path)?;
    let range = match span {
        Some(span) => json!({
            "start": { "line": span.start_line, "character": span.start_char },
            "end": { "line": span.end_line, "character": span.end_char },
        }),
        None => zero_range(),
    };
    Some(json!({ "uri": uri, "range": range }))
}

fn find_builtin_struct_source(roots: &[PathBuf], rel_source: &str, name: &str) -> Option<Value> {
    if rel_source.is_empty() {
        return None;
    }
    for root in roots {
        let path = root.join(rel_source);
        let Some(text) = read_regular_file(&path) else {
            continue;
        };
        if let Some(range) = find_rust_type_decl(&text, name) {
            return file_location(&path, &text, &range);
        }
    }
    None
}

fn find_builtin_method_source(
    roots: &[PathBuf],
    rel_source: &str,
    node_name: &str,
    method_name: &str,
) -> Option<Value> {
    if rel_source.is_empty() {
        return None;
    }
    for root in roots {
        let path = root.join(rel_source);
        let Some(text) = read_regular_file(&path) else {
            continue;
        };
        // Verify this file actually defines the widget/companion so an unrelated project
        // with the same relative path cannot produce a bogus jump.
        if find_rust_type_decl(&text, node_name).is_none() {
            continue;
        }
        if let Some(range) = find_method(&text, "impl", node_name, method_name) {
            return file_location(&path, &text, &range);
        }
    }
    None
}

fn find_element_method_source(
    roots: &[PathBuf],
    rel_source: &str,
    method_name: &str,
) -> Option<Value> {
    if rel_source.is_empty() {
        return None;
    }
    for root in roots {
        let path = root.join(rel_source);
        let Some(text) = read_regular_file(&path) else {
            continue;
        };
        if let Some(range) = find_method(&text, "trait", "IntoElement", method_name) {
            return file_location(&path, &text, &range);
        }
    }
    None
}

fn find_local_guide_section(
    roots: &[PathBuf],
    guide_link: &str,
    prop_name: Option<&str>,
) -> Option<Value> {
    let (file_part, anchor) = guide_link.split_once('#')?;
    for root in roots {
        let path = root.join("docs").join(file_part);
        let Some(text) = read_regular_file(&path) else {
            continue;
        };
        let heading = find_markdown_anchor(&text, anchor)?;
        let target = prop_name
            .and_then(|prop| find_markdown_prop_in_section(&text, heading.start, prop))
            .unwrap_or(heading);
        return file_location(&path, &text, &target);
    }
    None
}

fn builtin_doc_location(
    doc_cache: &mut BuiltinDocCache,
    name: &str,
    node: &Node,
    prop_name: Option<&str>,
) -> Option<Value> {
    let (path, content) = doc_cache.get_or_write(name, || render_builtin_doc(name, node))?;
    let range = prop_name
        .and_then(|prop| find_doc_property_heading(&content, prop))
        .unwrap_or(0..name.len().min(content.len()));
    file_location(&path, &content, &range)
}

fn builtin_element_doc_location(
    doc_cache: &mut BuiltinDocCache,
    prop_name: &str,
    prop: &Property,
) -> Option<Value> {
    let key = format!("Element_{prop_name}");
    let (path, content) = doc_cache.get_or_write(&key, || {
        format!(
            "# Element::{prop_name}\n\n```rust\n{}\n```\n\n{}\n",
            prop.signature, prop.docs
        )
    })?;
    let range = 2..(2 + "Element::".len() + prop_name.len()).min(content.len());
    file_location(&path, &content, &range)
}

fn render_builtin_doc(name: &str, node: &Node) -> String {
    let mut out = format!(
        "# {name}\n\n```rust\n{}\n```\n\n{}\n",
        node.signature, node.docs
    );
    if !node.properties.is_empty() {
        out.push_str("\n## `rsx!` Properties\n");
        for (prop_name, prop) in &node.properties {
            out.push_str(&format!(
                "\n### `{prop_name}`\n\n```rust\n{}\n```\n",
                prop.signature
            ));
            if !prop.docs.is_empty() {
                out.push_str(&format!("\n{}\n", prop.docs));
            }
        }
    }
    if let Some(article) = guide::article_for_widget(name) {
        out.push_str("\n---\n\n## Guide\n\n");
        out.push_str(article);
        out.push('\n');
    }
    out
}

fn find_doc_property_heading(content: &str, prop_name: &str) -> Option<Range<usize>> {
    let needle = format!("### `{prop_name}`");
    let start = content.find(&needle)?;
    let name_start = start + "### `".len();
    Some(name_start..name_start + prop_name.len())
}

fn find_rust_type_decl(text: &str, name: &str) -> Option<Range<usize>> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        for prefix in ["pub struct ", "pub enum ", "pub type ", "struct ", "enum "] {
            if let Some(rest) = trimmed.strip_prefix(prefix)
                && rest.starts_with(name)
                && rest[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
            {
                let start = offset + indent + prefix.len();
                return Some(start..start + name.len());
            }
        }
        offset += line.len();
    }
    None
}

/// Only jump to a direct method on the requested type. Several source
/// files define multiple widgets with the same constructor or builder names.
/// Fall back to the guide when the method lives in a separate module.
fn find_method(text: &str, kind: &str, owner: &str, method: &str) -> Option<Range<usize>> {
    let mut tokens = scan::code_tokens(text);
    let mut depth = 0usize;
    let mut in_owner = false;
    while let Some((_, token)) = tokens.next() {
        match (depth, token) {
            (0, t) if t == kind => {
                // Skip generic parameters in e.g. impl<T: Into<U>> List<T>.
                let mut angles = 0usize;
                let mut target = None;
                let mut previous = "";
                for (_, part) in tokens.by_ref() {
                    match part {
                        "<" => angles += 1,
                        ">" if previous != "-" => angles = angles.saturating_sub(1),
                        _ if angles > 0 => {}
                        "{" => {
                            in_owner = target == Some(owner);
                            depth = 1;
                            break;
                        }
                        ";" => break,
                        // A trait implementation is not an inherent method.
                        "for" => target = Some(""),
                        _ if target.is_none() => target = Some(part),
                        _ => {}
                    }
                    previous = part;
                }
            }
            (_, "{") => depth += 1,
            (_, "}") => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    in_owner = false;
                }
            }
            (1, "fn") if in_owner => {
                let (start, name) = tokens.next()?;
                if name == method {
                    return Some(start..start + name.len());
                }
            }
            _ => {}
        }
    }
    None
}

fn find_markdown_anchor(text: &str, anchor: &str) -> Option<Range<usize>> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let hashes = line.bytes().take_while(|b| *b == b'#').count();
        if hashes > 0 && line[hashes..].starts_with(' ') {
            let heading = line[hashes + 1..].trim();
            let slug: String = heading
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || "_- ".contains(*c))
                .map(|c| if c == ' ' { '-' } else { c })
                .collect();
            if slug == anchor {
                let start = offset + hashes + 1;
                return Some(start..start + heading.len());
            }
        }
        offset += line.len();
    }
    None
}

fn find_markdown_prop_in_section(
    text: &str,
    section_start: usize,
    prop_name: &str,
) -> Option<Range<usize>> {
    let backtick = format!("`{prop_name}`");
    let dot_backtick = format!("`.{prop_name}`");
    let mut offset = section_start;
    let mut first = true;
    for line in text[section_start..].split_inclusive('\n') {
        if !first && line.starts_with("## ") {
            break;
        }
        first = false;
        if line.trim_start().starts_with('|') {
            if let Some(pos) = line.find(&backtick) {
                let start = offset + pos + 1;
                return Some(start..start + prop_name.len());
            }
            if let Some(pos) = line.find(&dot_backtick) {
                let start = offset + pos + 2;
                return Some(start..start + prop_name.len());
            }
        }
        offset += line.len();
    }
    None
}

fn read_regular_file(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SOURCE_READ_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn file_location(path: &Path, text: &str, range: &Range<usize>) -> Option<Value> {
    let uri = path_to_file_uri(path)?;
    Some(json!({
        "uri": uri,
        "range": position::range(text, range),
    }))
}

fn zero_range() -> Value {
    json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": 0, "character": 0 },
    })
}

fn candidate_roots(workspace_roots: &[PathBuf], doc_uri: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for root in workspace_roots {
        if !roots.contains(root) {
            roots.push(root.clone());
        }
    }
    if let Some(doc_path) = file_uri_to_path(doc_uri) {
        let mut current = doc_path.parent();
        for _ in 0..MAX_ANCESTOR_STEPS {
            let Some(dir) = current else {
                break;
            };
            if dir.join("Cargo.toml").is_file() {
                let owned = dir.to_path_buf();
                if !roots.contains(&owned) {
                    roots.push(owned);
                }
            }
            current = dir.parent();
        }
    }
    roots
}

/// Extract local workspace root directories from LSP `initialize` parameters.
pub fn workspace_roots_from_initialize(params: &Value) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(folders) = params["workspaceFolders"].as_array() {
        for folder in folders {
            if let Some(uri) = folder["uri"].as_str()
                && let Some(path) = file_uri_to_path(uri)
                && path.is_dir()
                && !roots.contains(&path)
            {
                roots.push(path);
            }
        }
    }
    if let Some(uri) = params["rootUri"].as_str()
        && let Some(path) = file_uri_to_path(uri)
        && path.is_dir()
        && !roots.contains(&path)
    {
        roots.push(path);
    }
    if let Some(path_str) = params["rootPath"].as_str() {
        let path = PathBuf::from(path_str);
        if path.is_dir() && !roots.contains(&path) {
            roots.push(path);
        }
    }
    roots
}

/// Convert an existing local file path into an RFC 8089 `file://` URI.
pub fn path_to_file_uri(path: &Path) -> Option<String> {
    let canonical = fs::canonicalize(path).ok()?;
    if !canonical.is_file() {
        return None;
    }
    let raw = canonical.to_str()?;
    #[cfg(windows)]
    let normalized = {
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
        let slashes = stripped.replace('\\', "/");
        if slashes.starts_with('/') {
            slashes
        } else {
            format!("/{slashes}")
        }
    };
    #[cfg(not(windows))]
    let normalized = raw.to_owned();

    let mut uri = String::from("file://");
    for (idx, byte) in normalized.bytes().enumerate() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
            || (cfg!(windows) && byte == b':' && idx == 2);
        if keep {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(uri)
}

/// Convert a local `file://` URI into a filesystem path. Rejects non-local schemes and hosts.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
        format!("/{after_localhost}")
    } else if rest.starts_with('/') {
        rest.to_owned()
    } else {
        return None;
    };
    let decoded = percent_decode(&path_part)?;
    #[cfg(windows)]
    let decoded = {
        let bytes = decoded.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            decoded[1..].to_owned()
        } else {
            decoded
        }
    };
    Some(PathBuf::from(decoded))
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_val(*bytes.get(i + 1)?)?;
            let lo = hex_val(*bytes.get(i + 2)?)?;
            let value = (hi << 4) | lo;
            if value == 0 {
                return None;
            }
            out.push(value);
            i += 3;
        } else {
            if bytes[i] == 0 {
                return None;
            }
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
