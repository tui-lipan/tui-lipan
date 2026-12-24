//! `inspect` as a client sees it, from an app that is a crate of its own. It runs in a child
//! process because the control socket is set up through the environment.
#![cfg(all(unix, feature = "devtools", feature = "ui-snapshot-json"))]

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tui_lipan::prelude::*;

struct Page;

impl Component for Page {
    type State = ();
    type Properties = ();
    type Message = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let assign: fn(Element, &'static str) -> Element = Element::automation_id;
        VStack::new()
            .child(Text::new("plain"))
            .child(Button::new("Save").key("save").automation_id("chain"))
            .child(ui! {
                VStack::new() => {
                    Text::new("in ui").automation_id("ui"),
                }
            })
            .child(rsx! {
                VStack {
                    Text {
                        content: "in rsx",
                        automation_id: "rsx",
                    },
                }
            })
            .child(helper("helper"))
            .child(tracked("tracked"))
            .child(
                child(
                    || Card,
                    CardProps {
                        body: Text::new("body").automation_id("passed"),
                    },
                )
                .automation_id("mounted"),
            )
            .child(Memo::new(1).build(|| Text::new("memo").automation_id("memo")))
            .child(assign(Text::new("no call site").into(), "indirect"))
            .into()
    }
}

#[derive(Clone)]
struct CardProps {
    body: Element,
}

impl PartialEq for CardProps {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

struct Card;

impl Component for Card {
    type State = ();
    type Properties = CardProps;
    type Message = ();

    fn create_state(&self, _: &CardProps) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .child(Text::new("title").automation_id("own"))
            .child(ctx.props.body.clone())
            .into()
    }
}

fn helper(id: &'static str) -> Element {
    Text::new("helper").automation_id(id)
}

#[track_caller]
fn tracked(id: &'static str) -> Element {
    Text::new("tracked").automation_id(id)
}

/// Where `code` is in this file.
fn site(code: &str, component: &str) -> Value {
    let source = include_str!("inspect_source.rs");
    let at = source.find(code).unwrap();
    let before = &source[..at];
    json!({
        "file": "tests/inspect_source.rs",
        "line": before.matches('\n').count() + 1,
        "column": at - before.rfind('\n').unwrap(),
        "component": component,
    })
}

struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(dir: &Path) -> App {
    let mut app = App(Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_client_learns_where_a_control_is_written"])
        .env_clear()
        .current_dir(dir)
        .envs(
            [
                "HOME",
                "XDG_RUNTIME_DIR",
                "XDG_STATE_HOME",
                "XDG_CONFIG_HOME",
                "XDG_CACHE_HOME",
            ]
            .map(|name| (name, dir)),
        )
        .env("TUI_LIPAN_CONTROL", dir.join("app.sock"))
        .env("TUI_LIPAN_AUTOMATION_HEADLESS", "1")
        .env("INSPECT_TEST_CHILD", "1")
        .spawn()
        .unwrap());
    let until = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(dir.join("app.sock")).is_err() {
        assert!(Instant::now() < until && app.0.try_wait().unwrap().is_none());
        std::thread::yield_now();
    }
    app
}

fn ask(dir: &Path, command: &str) -> String {
    let mut socket = UnixStream::connect(dir.join("app.sock")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writeln!(socket, "tui-lipan/1 test 4000 {command}").unwrap();
    let mut reader = BufReader::new(socket);
    let mut header = String::new();
    reader.read_line(&mut header).unwrap();
    assert!(header.contains(" ok "), "{command}: {header}");
    let mut body = vec![0; header.split_whitespace().last().unwrap().parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    String::from_utf8(body).unwrap()
}

#[test]
fn a_client_learns_where_a_control_is_written() {
    if std::env::var_os("INSPECT_TEST_CHILD").is_some() {
        return tui_lipan::App::new().mount(Page).run().unwrap();
    }
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let _app = start(dir.path());
    let inspect =
        |target: &str| -> Value { serde_json::from_str(&ask(dir.path(), target)).unwrap() };

    for (id, code, component) in [
        ("chain", r#"automation_id("chain")"#, "Page"),
        ("ui", r#"automation_id("ui")"#, "Page"),
        ("rsx", r#"automation_id: "rsx""#, "Page"),
        ("helper", "automation_id(id)", "Page"),
        ("tracked", r#"tracked("tracked")"#, "Page"),
        ("mounted", r#"automation_id("mounted")"#, "Page"),
        // The card shows it, but the page wrote it.
        ("passed", r#"automation_id("passed")"#, "Page"),
        ("own", r#"automation_id("own")"#, "Card"),
        ("memo", r#"automation_id("memo")"#, "Page"),
    ] {
        let reply = inspect(&format!("inspect #{id}"));
        assert_eq!(reply["source"], site(code, component), "{id}");
    }

    // The framework's own code is not an answer, and a widget without an ID has none.
    for target in ["inspect #indirect", "inspect 0,0"] {
        let reply = inspect(target);
        assert!(reply["widget"].is_string(), "{reply}");
        assert_eq!(reply.get("source"), None, "{target}");
    }
    for command in ["hello", "keys", "snapshot", "snapshot json"] {
        let reply = ask(dir.path(), command);
        assert!(!reply.contains("inspect_source"), "{command}: {reply}");
    }
}
