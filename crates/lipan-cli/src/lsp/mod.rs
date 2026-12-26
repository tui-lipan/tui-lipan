//! `lipan lsp`: completion and hover inside `rsx!`, next to rust-analyzer.
//!
//! The server knows the open documents and the bundled API data. It reads no
//! files, starts no processes and opens no connections.

mod catalog;
mod position;
mod scan;
#[cfg(test)]
mod tests;

use catalog::{Catalog, Node, Role};
use scan::Symbol;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;

const HELP: &str = "lipan lsp

Serve completion and hover for rsx! over standard input and output. Your editor
starts this command. See https://docs.tui-lipan.dev/lsp for the setup.";

/// Far beyond any source file, so that a corrupt length cannot exhaust memory.
const MESSAGE_LIMIT: u64 = 64 << 20;
const HEADER_LIMIT: u64 = 8 << 10;

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const NOT_INITIALIZED: i32 = -32002;

pub fn run(args: &[OsString]) -> ExitCode {
    match args {
        [] => {}
        // Some clients add this to every server they start.
        [flag] if flag == "--stdio" => {}
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("lipan: {HELP}");
            return ExitCode::FAILURE;
        }
    }
    match serve(io::stdin().lock(), io::stdout().lock()) {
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
fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<bool> {
    let mut server = Server::new();
    while let Some(body) = read_message(&mut input)? {
        let reply = match serde_json::from_slice::<Value>(&body) {
            Ok(message) if message["method"] == "exit" => break,
            Ok(message) => server.receive(&message),
            Err(error) => Some(failure(&Value::Null, PARSE_ERROR, &error.to_string())),
        };
        if let Some(reply) = reply {
            let body = reply.to_string();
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
    snippets: bool,
    completion_markup: &'static str,
    hover_markup: &'static str,
}

type Reply = Result<Value, (i32, &'static str)>;

impl Server {
    fn new() -> Self {
        Self {
            phase: Phase::Starting,
            catalog: Catalog::load(),
            documents: HashMap::new(),
            snippets: false,
            completion_markup: "plaintext",
            hover_markup: "plaintext",
        }
    }

    /// Handle one message. Notifications and responses get no reply.
    fn receive(&mut self, message: &Value) -> Option<Value> {
        let id = &message["id"];
        let Some(method) = message["method"].as_str() else {
            let is_response = message.get("result").or(message.get("error")).is_some();
            return (!is_response).then(|| failure(id, INVALID_REQUEST, "no method"));
        };
        let params = &message["params"];
        if message.get("id").is_none() {
            if self.phase == Phase::Running {
                self.notify(method, params);
            }
            return None;
        }
        Some(match self.request(method, params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => failure(id, code, message),
        })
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
        self.phase = Phase::Running;
        json!({
            "capabilities": {
                "positionEncoding": "utf-16",
                "textDocumentSync": { "openClose": true, "change": 2 },
                "completionProvider": { "triggerCharacters": ["{", ","] },
                "hoverProvider": true,
            },
            "serverInfo": { "name": "lipan", "version": env!("CARGO_PKG_VERSION") },
        })
    }

    fn notify(&mut self, method: &str, params: &Value) {
        let document = &params["textDocument"];
        let Some(uri) = document["uri"].as_str() else {
            return;
        };
        match method {
            "textDocument/didOpen" => {
                if let Some(text) = document["text"].as_str() {
                    self.documents.insert(uri.to_owned(), text.to_owned());
                }
            }
            "textDocument/didChange" => {
                if let Some(text) = self.documents.get_mut(uri) {
                    for change in params["contentChanges"].as_array().into_iter().flatten() {
                        apply(text, change);
                    }
                }
            }
            "textDocument/didClose" => {
                self.documents.remove(uri);
            }
            _ => {}
        }
    }

    /// Run a request about a position in an open document.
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

    fn complete(&self, text: &str, offset: usize) -> Value {
        let is_node = |name: &str| self.catalog.node(name).is_some();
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
        let parent = entry.parent.and_then(|name| self.catalog.node(name));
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
        for (name, node) in self.catalog.children(entry.parent) {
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
        let is_node = |name: &str| self.catalog.node(name).is_some();
        let found = scan::symbol_at(text, offset, &is_node).and_then(|(range, symbol)| {
            let (signature, docs) = match symbol {
                Symbol::Node(name) => {
                    let node = self.catalog.node(name)?;
                    (&node.signature, &node.docs)
                }
                Symbol::Property { node, name } => {
                    let property = self.catalog.node(node)?.properties.get(name)?;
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
    match node.key {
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
