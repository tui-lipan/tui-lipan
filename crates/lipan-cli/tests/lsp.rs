//! A client session with the real executable over its standard streams.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};

const URI: &str = "untitled:view.rs";

struct Client {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Client {
    fn start() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_lipan"))
            .args(["lsp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()),
            process,
            id: 0,
        }
    }

    fn write(&mut self, body: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut length = 0;
        loop {
            let mut line = String::new();
            self.output.read_line(&mut line).unwrap();
            match line.trim_end().split_once(": ") {
                Some((_, value)) => length = value.parse().unwrap(),
                None => break,
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
    }

    /// Only requests get a reply, so a stray one fails the next check of an ID.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.write(
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string(),
        );
        let reply = self.read();
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    fn initialize(&mut self) -> Value {
        let text_document = json!({
            "completion": { "completionItem": {
                "snippetSupport": true, "documentationFormat": ["markdown"],
            } },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
        });
        let params = json!({ "capabilities": { "textDocument": text_document } });
        let reply = self.request("initialize", params);
        self.notify("initialized", json!({}));
        reply["result"].clone()
    }

    fn at(&mut self, method: &str, line: u32, character: u32) -> Value {
        let params = json!({
            "textDocument": { "uri": URI },
            "position": { "line": line, "character": character },
        });
        self.request(method, params)["result"].take()
    }

    fn exit(mut self) -> ExitStatus {
        self.notify("exit", Value::Null);
        self.process.wait().unwrap()
    }
}

fn item<'a>(completion: &'a Value, label: &str) -> &'a Value {
    let items = completion["items"].as_array().expect("a completion list");
    let item = items.iter().find(|item| item["label"] == label);
    item.unwrap_or_else(|| panic!("{label} is offered"))
}

#[test]
fn session_follows_edits_and_shuts_down() {
    let mut client = Client::start();
    let early = client.request("textDocument/hover", json!({}));
    assert_eq!(early["error"]["code"], -32002);

    let capabilities = client.initialize()["capabilities"].take();
    assert_eq!(capabilities["positionEncoding"], "utf-16");
    assert_eq!(capabilities["textDocumentSync"]["change"], 2);

    // The crab is two UTF-16 units, so byte or character counts miss the name.
    let text = "fn view() {\n    /* 🦀 */ rsx! { Bu }\n}\n";
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": {
            "uri": URI, "languageId": "rust", "version": 1, "text": text,
        } }),
    );
    let completion = client.at("textDocument/completion", 1, 22);
    let button = item(&completion, "Button");
    let range = json!({
        "start": { "line": 1, "character": 20 },
        "end": { "line": 1, "character": 22 },
    });
    assert_eq!(button["textEdit"]["range"], range);
    assert_eq!(button["textEdit"]["newText"], "Button { label: $0 }");
    assert_eq!(button["insertTextFormat"], 2);

    // Two changes in one notification apply in order.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 2 },
            "contentChanges": [
                { "range": range, "text": "Button { label: \"é\", }" },
                {
                    "range": {
                        "start": { "line": 1, "character": 40 },
                        "end": { "line": 1, "character": 40 },
                    },
                    "text": " on_",
                },
            ],
        }),
    );
    let completion = client.at("textDocument/completion", 1, 44);
    let on_click = item(&completion, "on_click");
    assert_eq!(on_click["textEdit"]["newText"], "on_click: ");
    assert_eq!(on_click["documentation"]["kind"], "markdown");
    let items = completion["items"].as_array().unwrap();
    assert!(items.iter().all(|item| item["label"] != "VStack"));

    let hover = client.at("textDocument/hover", 1, 31);
    let contents = hover["contents"]["value"].as_str().unwrap();
    assert!(contents.contains("pub fn new(label: impl Into<Arc<str>>) -> Self"));
    assert_eq!(hover["range"]["start"]["character"], 29);
    assert_eq!(client.at("textDocument/hover", 0, 4), Value::Null);

    // A change without a range replaces the document.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 3 },
            "contentChanges": [{ "text": "// rsx! { Bu" }],
        }),
    );
    assert_eq!(client.at("textDocument/completion", 0, 12), Value::Null);

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 4 },
            "contentChanges": [{ "text": "rsx! { Frame { } }" }],
        }),
    );
    assert!(client.at("textDocument/hover", 0, 8).is_object());
    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": URI } }),
    );
    assert_eq!(client.at("textDocument/hover", 0, 8), Value::Null);

    assert_eq!(
        client.request("shutdown", Value::Null)["result"],
        Value::Null
    );
    let late = client.request("textDocument/hover", json!({}));
    assert_eq!(late["error"]["code"], -32600);
    assert!(client.exit().success());
}

#[test]
fn protocol_errors_leave_the_session_usable() {
    let mut client = Client::start();
    client.initialize();
    client.write("{ not json");
    let reply = client.read();
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);

    // Unknown notifications and stray responses get no reply.
    client.notify("$/setTrace", json!({ "value": "off" }));
    client.write(r#"{"jsonrpc":"2.0","id":9,"result":null}"#);
    let unknown = client.request("textDocument/rename", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
    let malformed = client.request("textDocument/hover", json!({}));
    assert_eq!(malformed["error"]["code"], -32602);

    assert!(
        !client.exit().success(),
        "exit without shutdown is an error"
    );
}
