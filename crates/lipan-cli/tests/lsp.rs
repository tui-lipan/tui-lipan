//! A client session with the real executable over its standard streams.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};

const URI: &str = "untitled:view.rs";

struct Client {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
    diagnostics: HashMap<String, Vec<Value>>,
}

impl Client {
    fn start() -> Self {
        Self::start_with_args(&["lsp", "--stdio"])
    }

    fn start_with_args(args: &[&str]) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_lipan"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()),
            process,
            id: 0,
            diagnostics: HashMap::new(),
        }
    }

    fn write(&mut self, body: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn read_raw(&mut self) -> Value {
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

    /// Read messages until a JSON-RPC response arrives, recording any published
    /// diagnostics notifications received along the way.
    fn read_response(&mut self) -> Value {
        loop {
            let msg = self.read_raw();
            if msg.get("id").is_none() {
                if msg["method"] == "textDocument/publishDiagnostics"
                    && let Some(uri) = msg["params"]["uri"].as_str()
                {
                    let items = msg["params"]["diagnostics"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    self.diagnostics.insert(uri.to_owned(), items);
                }
                continue;
            }
            return msg;
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
    }

    /// Wait for the next `textDocument/publishDiagnostics` notification.
    fn next_diagnostics(&mut self) -> (String, Vec<Value>) {
        let msg = self.read_raw();
        assert_eq!(msg["method"], "textDocument/publishDiagnostics", "{msg}");
        let uri = msg["params"]["uri"].as_str().unwrap().to_owned();
        let items = msg["params"]["diagnostics"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        self.diagnostics.insert(uri.clone(), items.clone());
        (uri, items)
    }

    /// Only requests get a reply, so a stray one fails the next check of an ID.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.write(
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string(),
        );
        let reply = self.read_response();
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    fn initialize(&mut self) -> Value {
        self.initialize_with_root(None)
    }

    fn initialize_with_root(&mut self, root_uri: Option<&str>) -> Value {
        let text_document = json!({
            "completion": { "completionItem": {
                "snippetSupport": true, "documentationFormat": ["markdown"],
            } },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
        });
        let mut params = json!({ "capabilities": { "textDocument": text_document } });
        if let Some(root_uri) = root_uri {
            params["rootUri"] = json!(root_uri);
        }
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

fn path_to_uri(path: &std::path::Path) -> String {
    let canonical = fs::canonicalize(path).unwrap();
    let raw = canonical.to_str().unwrap().replace('\\', "/");
    if raw.starts_with('/') {
        format!("file://{raw}")
    } else {
        format!("file:///{raw}")
    }
}

#[test]
fn session_follows_edits_and_shuts_down() {
    let mut client = Client::start();
    let early = client.request("textDocument/hover", json!({}));
    assert_eq!(early["error"]["code"], -32002);

    let capabilities = client.initialize()["capabilities"].take();
    assert_eq!(capabilities["positionEncoding"], "utf-16");
    assert_eq!(capabilities["textDocumentSync"]["change"], 2);
    assert_eq!(capabilities["definitionProvider"], true);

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
    let reply = client.read_response();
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

#[test]
fn registry_completion_hover_definition_and_diagnostics_over_stdio() {
    let temp = tempfile::tempdir().unwrap();
    let manifest_path = temp.path().join("team-widgets.json");
    let manifest = serde_json::to_string_pretty(&json!({
        "schema": "tui-lipan.widget-registry/1",
        "name": "acme-widgets",
        "widgets": [
            {
                "name": "MetricCard",
                "category": "Display (Read-Only)",
                "description": "Compact KPI card with label, value, and delta badge",
                "crate": "acme-lipan-widgets",
                "version": "0.3.0",
                "import": "acme_lipan_widgets::MetricCard",
                "features": ["metrics"],
                "compatibility": {
                    "tui_lipan": ">=0.62",
                    "rust": "1.96"
                },
                "docs": "Displays a titled metric with an optional trend delta.",
                "properties": [
                    {
                        "name": "delta",
                        "type": "impl Into<Arc<str>>",
                        "default": "None",
                        "description": "Optional trend badge shown beside the value"
                    }
                ],
                "callbacks": [
                    {
                        "name": "on_select",
                        "payload": "MetricSelectEvent",
                        "description": "Fired when activated"
                    }
                ],
                "example": "MetricCard::new(\"Requests\", \"1,240/s\").delta(\"+4.2%\").into()"
            }
        ]
    }))
    .unwrap();
    fs::write(&manifest_path, &manifest).unwrap();

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let root_uri = path_to_uri(&repo_root);

    let mut client = Client::start_with_args(&[
        "lsp",
        "--stdio",
        "--registry",
        manifest_path.to_str().unwrap(),
    ]);
    client.initialize_with_root(Some(&root_uri));

    // 1. Open a file with confident rsx! mistakes -> diagnostics published immediately.
    let broken = "rsx! {\n    VStack {\n        child: x,\n        Button {},\n        ListItem { label: \"bad\" }\n    }\n}\n";
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": URI, "languageId": "rust", "version": 1, "text": broken } }),
    );
    let (diag_uri, diags) = client.next_diagnostics();
    assert_eq!(diag_uri, URI);
    let codes: Vec<_> = diags.iter().map(|d| d["code"].as_str().unwrap()).collect();
    assert!(codes.contains(&"disallowed-child-prop"), "{diags:?}");
    assert!(codes.contains(&"missing-constructor-key"), "{diags:?}");
    assert!(codes.contains(&"invalid-child-type"), "{diags:?}");

    // 2. Replace with valid built-in + registry + custom widget -> stale diagnostics cleared!
    let valid = "rsx! {\n    VStack {\n        MetricCard { delta: \"+4%\", on_select: cb },\n        Button { label: \"Go\", on_click: go },\n        CustomTeamWidget { extra: 1 }\n    }\n}\n";
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 2 },
            "contentChanges": [{ "text": valid }],
        }),
    );
    let (_, cleared) = client.next_diagnostics();
    assert!(
        cleared.is_empty(),
        "stale diagnostics must clear: {cleared:?}"
    );

    // 3. Completion inside MetricCard offers registry props & callbacks, and at root offers MetricCard.
    let prop_completion = client.at("textDocument/completion", 2, 23);
    let delta_item = item(&prop_completion, "delta");
    assert_eq!(
        delta_item["detail"],
        "pub fn delta(self, value: impl Into<Arc<str>>)"
    );
    let select_item = item(&prop_completion, "on_select");
    assert_eq!(
        select_item["detail"],
        "pub fn on_select(self, handler: Callback<MetricSelectEvent>)"
    );

    // 4. Hover on MetricCard and delta shows validated registry docs & compatibility.
    let card_hover = client.at("textDocument/hover", 2, 10);
    let card_md = card_hover["contents"]["value"].as_str().unwrap();
    assert!(
        card_md.contains("use acme_lipan_widgets::MetricCard;"),
        "{card_md}"
    );
    assert!(card_md.contains("tui-lipan `>=0.62`"), "{card_md}");
    let delta_hover = client.at("textDocument/hover", 2, 22);
    assert!(
        delta_hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Optional trend badge")
    );

    // 5. Go-to-definition on MetricCard & delta points to exact lines in local registry JSON.
    let expected_manifest_uri = path_to_uri(&manifest_path);
    let card_def = client.at("textDocument/definition", 2, 10);
    assert_eq!(card_def["uri"], expected_manifest_uri);
    let card_line = card_def["range"]["start"]["line"].as_u64().unwrap() as usize;
    assert!(
        manifest
            .lines()
            .nth(card_line)
            .unwrap()
            .contains("\"MetricCard\"")
    );

    let delta_def = client.at("textDocument/definition", 2, 22);
    assert_eq!(delta_def["uri"], expected_manifest_uri);
    let delta_line = delta_def["range"]["start"]["line"].as_u64().unwrap() as usize;
    assert!(
        manifest
            .lines()
            .nth(delta_line)
            .unwrap()
            .contains("\"delta\"")
    );

    // 6. Go-to-definition on built-in Button jumps to real local source in the checkout.
    let btn_def = client.at("textDocument/definition", 3, 10);
    assert!(
        btn_def["uri"]
            .as_str()
            .unwrap()
            .ends_with("/src/widgets/button/mod.rs"),
        "{btn_def}"
    );

    // 7. Go-to-definition on unknown custom widget returns null (never a bogus URI).
    assert_eq!(client.at("textDocument/definition", 4, 12), Value::Null);

    // 8. Re-introduce an error then close the document -> didClose clears diagnostics.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 3 },
            "contentChanges": [{ "text": "rsx! { Button {} }" }],
        }),
    );
    let (_, with_err) = client.next_diagnostics();
    assert_eq!(with_err.len(), 1);
    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": URI } }),
    );
    let (_, after_close) = client.next_diagnostics();
    assert!(after_close.is_empty());

    assert_eq!(
        client.request("shutdown", Value::Null)["result"],
        Value::Null
    );
    assert!(client.exit().success());
}

#[test]
fn lsp_cli_validates_registry_flags_without_polluting_stdout() {
    let temp = tempfile::tempdir().unwrap();

    // --help exits cleanly
    let help = Command::new(env!("CARGO_BIN_EXE_lipan"))
        .args(["lsp", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("--registry")
    );

    // Invalid registry inputs fail before starting LSP and never print to stdout.
    let shadow = temp.path().join("shadow.json");
    fs::write(
        &shadow,
        json!({
            "schema": "tui-lipan.widget-registry/1",
            "widgets": [{
                "name": "Button",
                "category": "Input",
                "description": "Shadows built-in",
                "import": "evil::Button"
            }]
        })
        .to_string(),
    )
    .unwrap();

    for args in [
        vec!["lsp", "--registry"],
        vec!["lsp", "--registry", temp.path().to_str().unwrap()],
        vec!["lsp", "--registry", shadow.to_str().unwrap()],
        vec!["lsp", "--unknown-flag"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_lipan"))
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(
            out.stdout.is_empty(),
            "LSP errors must not pollute stdout for {args:?}: {:?}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(!out.stderr.is_empty(), "{args:?}");
    }
}
