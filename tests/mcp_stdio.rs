//! The real stdio server and a child app with its own environment and private socket.
#![cfg(all(unix, feature = "mcp"))]

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tui_lipan::{McpDecision, McpPolicy, McpRequest, SemanticAction, prelude::*};

struct Demo {
    private_dialogs: bool,
}

#[derive(Default)]
struct State {
    draft: TextInput,
    checked: bool,
    log: String,
}

enum Msg {
    Click,
    FollowUp,
    Edit(InputEvent),
    Toggle,
    Forbidden,
}

impl Component for Demo {
    type State = State;
    type Properties = ();
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        if !ctx.is_agent_action() {
            ctx.state.log.push_str("local ");
        }
        match msg {
            Msg::Click => {
                ctx.state.log.push_str("click ");
                ctx.link().send(Msg::FollowUp);
            }
            Msg::FollowUp => ctx.state.log.push_str("follow-up "),
            Msg::Edit(event) => ctx.state.draft.apply(&event),
            Msg::Toggle => ctx.state.checked = !ctx.state.checked,
            Msg::Forbidden => ctx.state.log.push_str("forbidden "),
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        if self.private_dialogs {
            return VStack::new()
                .child(
                    Modal::new()
                        .title("secret title")
                        .child(Text::new("secret body").automation_id("body"))
                        .automation_id("dialog")
                        .sensitive_value(true),
                )
                .child(
                    Modal::new()
                        .title("hidden title")
                        .child(Text::new("hidden body").automation_id("hidden-body"))
                        .automation_id("hidden")
                        .semantic_hidden(),
                )
                .into();
        }
        let forbidden = ctx.link().callback(|_| Msg::Forbidden);
        VStack::new()
            .child(Text::new(ctx.state.log.clone()).automation_id("log"))
            .child(
                Button::new("Save")
                    .on_click(ctx.link().callback(|_| Msg::Click))
                    .automation_id("save"),
            )
            .child(
                Input::bound(&ctx.state.draft)
                    .placeholder("Draft")
                    .on_change(ctx.link().callback(Msg::Edit))
                    .automation_id("draft"),
            )
            .child(
                Checkbox::new(ctx.state.checked)
                    .label("Mark")
                    .on_toggle(ctx.link().callback(|_| Msg::Toggle))
                    .automation_id("mark"),
            )
            .child(
                Button::new("Private")
                    .on_click(forbidden.clone())
                    .automation_id("internal"),
            )
            .child(
                Button::new("Locked")
                    .on_click(forbidden.clone())
                    .automation_id("locked"),
            )
            .child(
                Button::new("Repeat")
                    .on_click(forbidden.clone())
                    .automation_id("first"),
            )
            .child(
                Button::new("Repeat")
                    .on_click(forbidden.clone())
                    .automation_id("second"),
            )
            .child(
                Button::new("Disabled")
                    .disabled(true)
                    .on_click(forbidden.clone())
                    .automation_id("disabled"),
            )
            .child(
                Frame::new()
                    .child(Button::new("Wrapped").on_click(forbidden))
                    .automation_id("wrapper")
                    .semantic_role(tui_lipan::SemanticRole::Button),
            )
            .child(
                Input::new("secret-value")
                    .mask(Some('*'))
                    .placeholder("secret-label")
                    .automation_id("masked"),
            )
            .child(
                Text::new("secret-name")
                    .automation_id("sensitive")
                    .sensitive_value(true),
            )
            .into()
    }
}

fn approve(request: &McpRequest<'_>) -> McpDecision {
    match (request.id.as_ref(), request.text) {
        ("locked", _) => McpDecision::RequireApproval,
        ("draft", Some("blocked")) => McpDecision::Deny,
        _ => McpDecision::Allow,
    }
}

fn run_app(mode: &str) {
    let policy = McpPolicy::new()
        .expose("log")
        .allow("save", SemanticAction::Click)
        .allow("draft", SemanticAction::SetValue)
        .allow("mark", SemanticAction::Toggle)
        .allow("mark", SemanticAction::Focus)
        .allow("locked", SemanticAction::Click)
        .allow("first", SemanticAction::Click)
        .allow("second", SemanticAction::Click)
        .allow("disabled", SemanticAction::Click)
        .allow("wrapper", SemanticAction::Click)
        .allow("masked", SemanticAction::SetValue)
        .expose("sensitive")
        .approve_with(approve);
    let app = match mode {
        "empty" => App::new().mcp(McpPolicy::default()),
        "dialogs" => App::new().mcp(
            McpPolicy::new()
                .expose("dialog")
                .expose("body")
                .expose("hidden")
                .expose("hidden-body"),
        ),
        "developer" => App::new(),
        _ => App::new().mcp(policy),
    };
    app.mount(Demo {
        private_dialogs: mode == "dialogs",
    })
    .run()
    .unwrap();
}

struct AppChild(Child);
impl Drop for AppChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn start(dir: &Path, mode: &str) -> AppChild {
    let mut child = AppChild(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "live_mcp"])
            .env_clear()
            .current_dir(dir)
            .env("HOME", dir)
            .env("XDG_RUNTIME_DIR", dir)
            .env("XDG_STATE_HOME", dir)
            .env("XDG_CONFIG_HOME", dir)
            .env("XDG_CACHE_HOME", dir)
            .env("TUI_LIPAN_CONTROL", dir.join("app.sock"))
            .env("TUI_LIPAN_AUTOMATION_HEADLESS", "1")
            .env("MCP_TEST_CHILD", mode)
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(dir.join("app.sock")).is_err() {
        assert!(Instant::now() < until && child.0.try_wait().unwrap().is_none());
        std::thread::yield_now();
    }
    child
}

fn raw(path: &Path, command: &str) -> (String, String) {
    let mut socket = UnixStream::connect(path).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    writeln!(socket, "tui-lipan/1 test 2000 {command}").unwrap();
    let mut reader = BufReader::new(socket);
    let mut header = String::new();
    reader.read_line(&mut header).unwrap();
    let mut data = vec![0; header.split_whitespace().last().unwrap().parse().unwrap()];
    reader.read_exact(&mut data).unwrap();
    (header, String::from_utf8(data).unwrap())
}

fn open_bridge(path: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_tui-lipan-mcp"))
        .env_clear()
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn bridge(path: &Path, messages: &[Value]) -> Vec<Value> {
    let mut child = open_bridge(path);
    let mut stdin = child.stdin.take().unwrap();
    for message in messages {
        writeln!(stdin, "{message}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn call(id: usize, tool: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":arguments}})
}

fn inspect(reply: &Value) -> Value {
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn control<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
    snapshot["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()
}

#[test]
fn live_mcp() {
    if let Ok(mode) = std::env::var("MCP_TEST_CHILD") {
        return run_app(&mode);
    }
    let dir = private_dir();
    let path = dir.path().join("app.sock");
    let app = start(dir.path(), "restricted");
    // Wait for the first reply, including the chmod after bind, before checking the mode.
    assert!(raw(&path, "ping").0.contains(" ok "));
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    for command in [
        "keys",
        "snapshot",
        "snapshot json",
        "snapshot png",
        "highlight internal",
        "inspect #save",
        "act click:#internal",
        "act click:@button=Private",
        "act click:1,1",
        "mcp act []",
        r#"mcp act {"id":"save","name":"Private","action":"click"}"#,
        r#"mcp act {"id":"save","action":"click","text":"undeclared"}"#,
        r#"mcp act {"id":"draft","action":"set_text","text":"ok\nquit"}"#,
        "act key:enter",
        "act checkpoint:leak",
        "quit",
        r#"mcp act {"action":"click","id":"locked","approved":true}"#,
        r#"mcp act {"action":"click","id":"locked"}"#,
        r#"mcp act {"action":"click","name":"Private"}"#,
        r#"mcp act {"action":"click","id":"wrapper"}"#,
        r#"mcp act {"action":"click","id":"disabled"}"#,
        r#"mcp act {"action":"click","name":"Repeat"}"#,
        r#"mcp act {"action":"set_text","id":"masked","text":"oops"}"#,
        r#"mcp act {"action":"focus","id":"draft"}"#,
        r#"mcp act {"action":"set_text","name":"Draft","text":"blocked"}"#,
    ] {
        let (header, body) = raw(&path, command);
        assert!(header.contains(" err "), "{command} {body}");
        assert!(!body.contains("secret"));
    }
    assert!(!dir.path().join("automation-artifacts").exists());
    let init = json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{
        "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}});
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let requests = [
        call(0, "lipan_act", json!({"action":"click","id":"save"})),
        init.clone(),
        ready.clone(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        call(3, "lipan_inspect", json!({})),
        call(4, "lipan_act", json!({"action":"click","name":"Save"})),
        call(5, "lipan_act", json!({"action":"focus","id":"mark"})),
        call(6, "lipan_act", json!({"action":"toggle","name":"Mark"})),
        call(
            7,
            "lipan_act",
            json!({"action":"set_text","name":"Draft","text":"żółć; click:#internal"}),
        ),
        call(8, "lipan_act", json!({"action":"click","id":"locked"})),
        call(9, "lipan_act", json!({"action":"click","id":"internal"})),
        call(
            10,
            "lipan_act",
            json!({"action":"click","name":"Save\ntui-lipan/1 x 100 quit"}),
        ),
        call(
            11,
            "lipan_act",
            json!({"action":"click","id":"locked","approved":true}),
        ),
        call(12, "lipan_inspect", json!({})),
    ];
    let replies = bridge(&path, &requests);
    assert_eq!(replies.len(), 13);
    assert!(replies[0]["error"].is_object());
    assert_eq!(replies[1]["id"], "init");
    assert!(replies[1]["result"]["capabilities"]["tools"].is_object());
    assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), 2);
    let before = inspect(&replies[3]);
    for hidden in ["secret", "Private", "internal", "Wrapped"] {
        assert!(!before.to_string().contains(hidden));
    }
    for id in ["sensitive", "masked"] {
        assert_eq!(control(&before, id), &json!({"id":id,"redacted":true}));
    }
    assert_eq!(control(&before, "draft")["value"], "");
    assert_eq!(control(&before, "draft")["actions"], json!(["set_text"]));
    assert_eq!(control(&before, "save")["actions"], json!(["click"]));
    for id in ["log", "wrapper", "disabled"] {
        assert_eq!(control(&before, id)["actions"], json!([]));
    }
    for reply in &replies[4..8] {
        assert_eq!(reply["result"]["isError"], false, "{reply} {before}");
    }
    for reply in &replies[8..11] {
        assert_eq!(reply["result"]["isError"], true, "{reply}");
    }
    assert_eq!(replies[11]["error"]["code"], -32602);
    let after = inspect(&replies[12]);
    assert_eq!(control(&after, "log")["name"], "click follow-up ");
    assert_eq!(control(&after, "draft")["value"], "żółć; click:#internal");
    assert_eq!(control(&after, "mark")["checked"], "True");
    assert_eq!(control(&after, "mark")["focused"], true);

    // Keep a client alive across a restart. A failed action has an unknown
    // outcome, so only a new request may open and negotiate a new connection.
    let mut live = AppChild(open_bridge(&path));
    let mut input = live.0.stdin.take().unwrap();
    let mut output = BufReader::new(live.0.stdout.take().unwrap()).lines();
    writeln!(input, "{init}\n{ready}").unwrap();
    assert!(output.next().unwrap().unwrap().contains("serverInfo"));
    let mut send = |request: Value| -> Value {
        writeln!(input, "{request}").unwrap();
        serde_json::from_str(&output.next().unwrap().unwrap()).unwrap()
    };
    inspect(&send(call(1, "lipan_inspect", json!({}))));
    drop(app);
    std::fs::remove_file(&path).unwrap();
    let _fresh = start(dir.path(), "restricted");
    let failed = send(call(2, "lipan_act", json!({"action":"click","id":"save"})));
    assert_eq!(failed["result"]["isError"], true);
    let fresh = inspect(&send(call(3, "lipan_inspect", json!({}))));
    assert_eq!(control(&fresh, "log")["name"], "");
    drop(live);

    for mode in ["empty", "dialogs", "developer"] {
        let private = private_dir();
        let _child = start(private.path(), mode);
        let socket = private.path().join("app.sock");
        let replies = bridge(
            &socket,
            &[
                init.clone(),
                ready.clone(),
                call(2, "lipan_inspect", json!({})),
            ],
        );
        if mode == "empty" {
            assert_eq!(inspect(&replies[1])["controls"], json!([]));
        } else if mode == "dialogs" {
            assert_eq!(
                inspect(&replies[1])["controls"],
                json!([{"id":"dialog", "redacted":true}])
            );
        } else {
            assert_eq!(replies[1]["result"]["isError"], true);
            assert!(raw(&socket, "keys").1.contains("internal"));
        }
    }
}
