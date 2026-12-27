//! `lipan lsp`: completion, hover, go-to-definition and diagnostics inside `rsx!`,
//! next to rust-analyzer.
//!
//! The server knows the open documents, the bundled API data and any `--registry`
//! JSON catalogs explicitly passed on the command line. It starts no processes,
//! opens no connections and never scans directories.

mod catalog;
mod definition;
mod diagnostics;
mod position;
mod scan;
#[cfg(test)]
mod tests;

use catalog::{Catalog, Node, Role};
use definition::BuiltinDocCache;
use scan::Symbol;
pub(crate) use scan::code_tokens;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "lipan lsp [--stdio] [--registry PATH]...

Serve completion, hover, go-to-definition and diagnostics for rsx! over
standard input and output. Your editor starts this command.

Options:
  --stdio           Accepted for editor client compatibility
  --registry PATH   Load an offline JSON widget catalog (repeatable)

See https://docs.tui-lipan.dev/lsp for editor setup.";

/// Far beyond any source file, so that a corrupt length cannot exhaust memory.
const MESSAGE_LIMIT: u64 = 64 << 20;
const HEADER_LIMIT: u64 = 8 << 10;

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const NOT_INITIALIZED: i32 = -32002;

enum CliAction {
    Help,
    Serve { registries: Vec<PathBuf> },
}

fn parse_args(args: &[OsString]) -> Result<CliAction, String> {
    let mut registries = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (text.as_ref(), None),
        };
        match flag {
            "--help" | "-h" => return Ok(CliAction::Help),
            // Some clients add this to every server they start.
            "--stdio" => {
                if inline.is_some() {
                    return Err("--stdio does not take a value".to_owned());
                }
            }
            "--registry" => {
                let path = match inline {
                    Some(value) if !value.is_empty() => PathBuf::from(value),
                    Some(_) => return Err("--registry requires a file path".to_owned()),
                    None => iter
                        .next()
                        .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                        .map(PathBuf::from)
                        .ok_or_else(|| "--registry requires a file path".to_owned())?,
                };
                registries.push(path);
            }
            _ => return Err(format!("unknown argument {text}\n\n{HELP}")),
        }
    }
    Ok(CliAction::Serve { registries })
}

pub fn run(args: &[OsString]) -> ExitCode {
    let registries = match parse_args(args) {
        Ok(CliAction::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(CliAction::Serve { registries }) => registries,
        Err(error) => {
            eprintln!("lipan: {error}");
            return ExitCode::FAILURE;
        }
    };
    let loaded = match crate::widgets::load_registries_with_spans(&registries) {
        Ok(loaded) => loaded,
        Err(failure) => {
            eprintln!("lipan: {}", failure.message);
            return ExitCode::FAILURE;
        }
    };
    let catalog = Catalog::load_with_registries(&loaded);
    match serve(io::stdin().lock(), io::stdout().lock(), catalog) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("lipan: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Answer messages until `exit` or the end of input. Returns whether the
/// client asked for a shutdown first, which decides the exit code.
fn serve(mut input: impl BufRead, mut output: impl Write, catalog: Catalog) -> io::Result<bool> {
    let mut server = Server::with_catalog(catalog);
    while let Some(body) = read_message(&mut input)? {
        let outgoing = match serde_json::from_slice::<Value>(&body) {
            Ok(message) if message["method"] == "exit" => break,
            Ok(message) => server.receive(&message),
            Err(error) => vec![failure(&Value::Null, PARSE_ERROR, &error.to_string())],
        };
        for message in outgoing {
            let body = message.to_string();
            write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
            output.flush()?;
        }
    }
    Ok(server.phase == Phase::ShutDown)
}

/// Read one message body, or `None` at the end of input.
fn read_message(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = |text: &str| io::Error::new(io::ErrorKind::InvalidData, text);
    let mut length = None;
    let mut first = true;
    loop {
        let mut line = String::new();
        input.by_ref().take(HEADER_LIMIT).read_line(&mut line)?;
        if line.is_empty() && first {
            return Ok(None);
        }
        if !line.ends_with('\n') {
            return Err(invalid("incomplete message header"));
        }
        first = false;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse::<u64>().ok();
        }
    }
    let length = length
        .filter(|length| *length <= MESSAGE_LIMIT)
        .ok_or_else(|| invalid("missing or invalid Content-Length"))?;
    let mut body = Vec::new();
    input.by_ref().take(length).read_to_end(&mut body)?;
    if body.len() as u64 != length {
        return Err(invalid("incomplete message"));
    }
    Ok(Some(body))
}

fn failure(id: &Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn publish_diagnostics(uri: &str, version: Option<i64>, diagnostics: Vec<Value>) -> Value {
    let mut params = json!({
        "uri": uri,
        "diagnostics": diagnostics,
    });
    if let Some(version) = version {
        params["version"] = json!(version);
    }
    json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": params,
    })
}

#[derive(PartialEq)]
enum Phase {
    Starting,
    Running,
    ShutDown,
}

struct Server {
    phase: Phase,
    catalog: Catalog,
    /// Text of the open documents, by URI.
    documents: HashMap<String, String>,
    workspace_roots: Vec<PathBuf>,
    doc_cache: BuiltinDocCache,
    snippets: bool,
    completion_markup: &'static str,
    hover_markup: &'static str,
}

type Reply = Result<Value, (i32, &'static str)>;

impl Server {
    fn with_catalog(catalog: Catalog) -> Self {
        Self {
            phase: Phase::Starting,
            catalog,
            documents: HashMap::new(),
            workspace_roots: Vec::new(),
            doc_cache: BuiltinDocCache::default(),
            snippets: false,
            completion_markup: "plaintext",
            hover_markup: "plaintext",
        }
    }

    /// Handle one message. Returns any replies or server notifications to emit.
    fn receive(&mut self, message: &Value) -> Vec<Value> {
        let id = &message["id"];
        let Some(method) = message["method"].as_str() else {
            let is_response = message.get("result").or(message.get("error")).is_some();
            return if is_response {
                Vec::new()
            } else {
                vec![failure(id, INVALID_REQUEST, "no method")]
            };
        };
        let params = &message["params"];
        if message.get("id").is_none() {
            if self.phase == Phase::Running {
                return self.notify(method, params);
            }
            return Vec::new();
        }
        vec![match self.request(method, params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => failure(id, code, message),
        }]
    }

    fn request(&mut self, method: &str, params: &Value) -> Reply {
        match (&self.phase, method) {
            (Phase::Starting, "initialize") => Ok(self.initialize(params)),
            (Phase::Starting, _) => Err((NOT_INITIALIZED, "send initialize first")),
            (Phase::ShutDown, _) => Err((INVALID_REQUEST, "the server is shut down")),
            (Phase::Running, "initialize") => Err((INVALID_REQUEST, "already initialized")),
            (Phase::Running, "shutdown") => {
                self.phase = Phase::ShutDown;
                self.documents.clear();
                Ok(Value::Null)
            }
            (Phase::Running, "textDocument/completion") => self.at(params, Self::complete),
            (Phase::Running, "textDocument/hover") => self.at(params, Self::hover),
            (Phase::Running, "textDocument/definition") => self.definition(params),
            (Phase::Running, _) => Err((METHOD_NOT_FOUND, "unsupported method")),
        }
    }

    fn initialize(&mut self, params: &Value) -> Value {
        let client = &params["capabilities"]["textDocument"];
        let item = &client["completion"]["completionItem"];
        let markup = |formats: &Value| {
            let formats = formats.as_array().map_or(&[][..], Vec::as_slice);
            match formats.iter().any(|format| format == "markdown") {
                true => "markdown",
                false => "plaintext",
            }
        };
        self.snippets = item["snippetSupport"] == true;
        self.completion_markup = markup(&item["documentationFormat"]);
        self.hover_markup = markup(&client["hover"]["contentFormat"]);
        self.workspace_roots = definition::workspace_roots_from_initialize(params);
        self.phase = Phase::Running;
        json!({
            "capabilities": {
                "positionEncoding": "utf-16",
                "textDocumentSync": { "openClose": true, "change": 2 },
                "completionProvider": { "triggerCharacters": ["{", ","] },
                "hoverProvider": true,
                "definitionProvider": true,
            },
            "serverInfo": { "name": "lipan", "version": env!("CARGO_PKG_VERSION") },
        })
    }

    fn notify(&mut self, method: &str, params: &Value) -> Vec<Value> {
        let document = &params["textDocument"];
        let Some(uri) = document["uri"].as_str() else {
            return Vec::new();
        };
        let version = document["version"].as_i64();
        match method {
            "textDocument/didOpen" => {
                if let Some(text) = document["text"].as_str() {
                    self.documents.insert(uri.to_owned(), text.to_owned());
                    let items = diagnostics::collect(text, &self.catalog);
                    return vec![publish_diagnostics(uri, version, items)];
                }
            }
            "textDocument/didChange" => {
                if let Some(text) = self.documents.get_mut(uri) {
                    for change in params["contentChanges"].as_array().into_iter().flatten() {
                        apply(text, change);
                    }
                    let items = diagnostics::collect(text, &self.catalog);
                    return vec![publish_diagnostics(uri, version, items)];
                }
            }
            "textDocument/didClose" => {
                if self.documents.remove(uri).is_some() {
                    return vec![publish_diagnostics(uri, None, Vec::new())];
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// Run a read-only request about a position in an open document.
    fn at(&self, params: &Value, answer: fn(&Self, &str, usize) -> Value) -> Reply {
        let uri = params["textDocument"]["uri"]
            .as_str()
            .ok_or((INVALID_PARAMS, "no document URI"))?;
        let Some(text) = self.documents.get(uri) else {
            return Ok(Value::Null);
        };
        let offset = position::offset(text, &params["position"])
            .ok_or((INVALID_PARAMS, "invalid position"))?;
        Ok(answer(self, text, offset))
    }

    fn definition(&mut self, params: &Value) -> Reply {
        let uri = params["textDocument"]["uri"]
            .as_str()
            .ok_or((INVALID_PARAMS, "no document URI"))?;
        let Some(text) = self.documents.get(uri) else {
            return Ok(Value::Null);
        };
        let offset = position::offset(text, &params["position"])
            .ok_or((INVALID_PARAMS, "invalid position"))?;
        let found = definition::resolve(
            text,
            offset,
            uri,
            &self.catalog,
            &self.workspace_roots,
            &mut self.doc_cache,
        );
        Ok(found.unwrap_or(Value::Null))
    }

    fn complete(&self, text: &str, offset: usize) -> Value {
        let is_node = |qualifier: Option<&str>, name: &str| {
            self.catalog.resolve_node(qualifier, name).is_some()
        };
        let Some(entry) = scan::entry_at(text, offset, &is_node) else {
            return Value::Null;
        };
        let range = position::range(text, &entry.word);
        let next = scan::following(text, entry.word.end);
        let item = |name: &str, order: String, kind: u8, signature: &str, docs: &str| {
            json!({
                "label": name,
                "kind": kind,
                "detail": signature,
                "documentation": { "kind": self.completion_markup, "value": docs },
                "sortText": format!("{order}{name}"),
            })
        };
        let mut items = Vec::new();
        let parent = entry
            .parent
            .and_then(|p| self.catalog.resolve_node(p.qualifier, p.name));
        if entry.properties
            && let Some(parent) = parent
        {
            for (name, property) in &parent.properties {
                // List what is already set last. Some builders add on every call.
                let order = match (entry.used.contains(&name.as_str()), property.role) {
                    (true, _) => 5,
                    (false, Role::Constructor) => 0,
                    (false, Role::Builder) => 1,
                    (false, Role::Callback) => 2,
                    (false, Role::Element) => 4,
                };
                let kind = match property.role {
                    Role::Callback => 23, // Event
                    _ => 10,              // Property
                };
                let mut item = item(
                    name,
                    order.to_string(),
                    kind,
                    &property.signature,
                    &property.docs,
                );
                let suffix = if next == Some(b':') { "" } else { ": " };
                item["textEdit"] = json!({ "range": range, "newText": format!("{name}{suffix}") });
                items.push(item);
            }
        }
        for (name, node) in self.catalog.children(parent) {
            // 7 is Class.
            let mut item = item(name, "3".into(), 7, &node.signature, &node.docs);
            let text = if self.snippets && next != Some(b'{') {
                item["insertTextFormat"] = json!(2);
                snippet(name, node)
            } else {
                name.to_owned()
            };
            item["textEdit"] = json!({ "range": range, "newText": text });
            items.push(item);
        }
        json!({ "isIncomplete": false, "items": items })
    }

    fn hover(&self, text: &str, offset: usize) -> Value {
        let is_node = |qualifier: Option<&str>, name: &str| {
            self.catalog.resolve_node(qualifier, name).is_some()
        };
        let found = scan::symbol_at(text, offset, &is_node).and_then(|(range, symbol)| {
            let (signature, docs) = match symbol {
                Symbol::Node(node_ref) => {
                    let node = self
                        .catalog
                        .resolve_node(node_ref.qualifier, node_ref.name)?;
                    (&node.signature, &node.docs)
                }
                Symbol::Property { node, name } => {
                    let property = self
                        .catalog
                        .resolve_node(node.qualifier, node.name)?
                        .properties
                        .get(name)?;
                    (&property.signature, &property.docs)
                }
            };
            let value = match self.hover_markup {
                "markdown" => format!("```rust\n{signature}\n```\n\n{docs}"),
                _ => format!("{signature}\n\n{docs}"),
            };
            Some(json!({
                "contents": { "kind": self.hover_markup, "value": value },
                "range": position::range(text, &range),
            }))
        });
        found.unwrap_or(Value::Null)
    }
}

fn snippet(name: &str, node: &Node) -> String {
    match node.key.as_deref() {
        Some(key) => format!("{name} {{ {key}: $0 }}"),
        None => format!("{name} {{ $0 }}"),
    }
}

/// Apply one content change. Without a range it replaces the document.
fn apply(text: &mut String, change: &Value) {
    let Some(new) = change["text"].as_str() else {
        return;
    };
    let Some(range) = change.get("range").filter(|range| !range.is_null()) else {
        new.clone_into(text);
        return;
    };
    let start = position::offset(text, &range["start"]);
    let end = position::offset(text, &range["end"]);
    if let (Some(start), Some(end)) = (start, end)
        && start <= end
    {
        text.replace_range(start..end, new);
    }
}
