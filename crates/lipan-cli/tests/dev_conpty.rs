//! Exercise the real supervisor, Cargo and native runner under Windows ConPTY.
#![cfg(windows)]

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, io, process::Command};
use tui_lipan::{TerminalPty, TerminalPtyConfig, TerminalPtyEvent, TerminalScreen};

const LIPAN: &str = env!("CARGO_BIN_EXE_lipan");
const CHILD: &str = "LIPAN_CONPTY_TEST_CHILD";

// Run inside the same private console as the CLI so its modes remain observable
// after the CLI has quit. Start without VT processing to test restoration.
fn host(expect_failure: bool) {
    use winapi_util::console::{mode, set_mode};

    let input = mode(io::stdin()).unwrap();
    let output = mode(io::stdout()).unwrap() & !0x0004;
    set_mode(io::stdout(), output).unwrap();
    let status = Command::new(LIPAN)
        .arg("dev")
        .env("CARGO_BUILD_JOBS", "2")
        .env(
            "CARGO_TARGET_DIR",
            Path::new(LIPAN).parent().unwrap().join("conpty-app"),
        )
        .status()
        .unwrap();
    assert_eq!(mode(io::stdin()).unwrap(), input);
    assert_eq!(mode(io::stdout()).unwrap(), output);
    assert_eq!(!status.success(), expect_failure);
}

struct Console {
    pty: TerminalPty,
    events: mpsc::Receiver<TerminalPtyEvent>,
    screen: TerminalScreen,
    bytes: Vec<u8>,
}

impl Console {
    fn start(dir: &Path, action: &str) -> Self {
        let exe = env::current_exe().unwrap();
        let mut config = TerminalPtyConfig::new(exe.to_str().unwrap().to_owned())
            .size(100, 24)
            .arg("--ignored")
            .arg("--nocapture")
            .cwd(dir.to_str().unwrap().to_owned())
            .env(CHILD, action.to_owned());
        for (name, _) in env::vars_os() {
            if let Some(name) = name.to_str()
                && name.starts_with("TUI_LIPAN_")
            {
                config = config.env_remove(name.to_owned());
            }
        }
        let (tx, events) = mpsc::channel();
        let pty = TerminalPty::spawn(config, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        Self {
            pty,
            events,
            screen: TerminalScreen::new(24, 100, 0),
            bytes: Vec::new(),
        }
    }

    fn wait(&mut self, expected: &[&str], gone: &str) {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let event = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|e| {
                    panic!("waiting for {expected:?}: {e}\n{}", self.screen.snapshot())
                });
            match event {
                TerminalPtyEvent::Output(bytes) => {
                    self.bytes.extend_from_slice(&bytes);
                    self.screen.process_bytes(&bytes);
                    for reply in self.screen.drain_responses() {
                        self.pty.write(&reply).unwrap();
                    }
                    if !expected.is_empty()
                        && self.screen.is_alternate_screen()
                        && expected.iter().all(|s| self.screen.snapshot().contains(s))
                        && (gone.is_empty() || !self.screen.snapshot().contains(gone))
                    {
                        return;
                    }
                }
                TerminalPtyEvent::Exited(code) => {
                    assert!(
                        code == 0 && expected.is_empty(),
                        "exit {code}, waiting for {expected:?}\n{}",
                        self.screen.snapshot()
                    );
                    let raw = String::from_utf8_lossy(&self.bytes);
                    assert_eq!(raw.matches("\x1b[?1049h").count(), 1);
                    assert_eq!(raw.matches("\x1b[?1049l").count(), 1);
                    assert!(!self.screen.is_alternate_screen());
                    assert!(self.screen.render_snapshot().cursor_visible);
                    return;
                }
                TerminalPtyEvent::Error(message) => panic!("{message}"),
            }
        }
    }
}

#[test]
#[ignore = "builds a disposable app with Cargo in a private pseudoconsole"]
fn reload_in_conpty() {
    if let Ok(action) = env::var(CHILD) {
        return host(action == "fail");
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let app = tempfile::tempdir().unwrap();
    fs::create_dir(app.path().join("src")).unwrap();
    let manifest = format!(
        r#"
[package]
name = "conpty-draft"
version = "0.1.0"
edition = "2024"
[workspace]
[dependencies]
tui-lipan = {{ path = {}, default-features = false }}
serde_json = "1"
"#,
        serde_json::to_string(root).unwrap()
    );
    fs::write(app.path().join("Cargo.toml"), manifest).unwrap();
    let main = app.path().join("src/main.rs");
    let draft = fs::read_to_string(root.join("examples/dev_reload.rs"))
        .unwrap()
        .replace(
            "App::new()",
            r#"if std::path::Path::new("fail").exists() { std::process::exit(42); }
    App::new()"#,
        );
    fs::write(&main, &draft).unwrap();
    let mut session = Console::start(app.path(), "quit");
    session.wait(&["Esc to quit"], "");
    session.pty.write(b"\tseaglass").unwrap();
    session.wait(&["seaglass"], "");
    let shorter = draft.replace("Tab to move   Esc to quit", "Short");
    fs::write(&main, &shorter).unwrap();
    session.wait(&["Short", "seaglass"], "Esc to quit");
    fs::write(&main, shorter.replace("Short", "Done")).unwrap();
    session.wait(&["Done", "seaglass"], "Short");
    session.pty.write(b"\x1b").unwrap();
    session.wait(&[], "");
    let mut failed = Console::start(app.path(), "fail");
    failed.wait(&["Done"], "");
    // Neither the replacement nor a recovery launch can mount.
    fs::write(app.path().join("fail"), "").unwrap();
    fs::write(&main, draft).unwrap();
    failed.wait(&[], "");
}
