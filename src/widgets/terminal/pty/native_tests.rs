//! Exercise the real host transport, including ConPTY on Windows.
use super::super::{TerminalScreen, encode_paste};
use super::{TerminalPty, TerminalPtyConfig, TerminalPtyEvent};
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(unix)]
fn child(image: &str) -> TerminalPtyConfig {
    TerminalPtyConfig::new("/bin/sh")
        .arg("-c")
        .arg(
            r#"printf 'READY\n'
           IFS= read -r line
           printf '%s' "$TUI_LIPAN_TEST_IMAGE"
           printf 'ACK-%s-%s\n' "$line" "$(stty size)"
           IFS= read -r line
           printf 'DONE-%s\n' "$line""#,
        )
        .env("TUI_LIPAN_TEST_IMAGE", image)
}

#[cfg(windows)]
fn child(_image: &str) -> TerminalPtyConfig {
    TerminalPtyConfig::new("powershell.exe")
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(
            r#"[Console]::WriteLine('READY')
               $line = [Console]::ReadLine()
               [Console]::WriteLine("ACK-$line-$([Console]::WindowHeight) $([Console]::WindowWidth)")
               $line = [Console]::ReadLine()
               [Console]::WriteLine("DONE-$line")"#,
        )
}

struct Session {
    pty: TerminalPty,
    screen: TerminalScreen,
    events: mpsc::Receiver<TerminalPtyEvent>,
}

impl Session {
    fn start(image: &str) -> Self {
        let (tx, events) = mpsc::channel();
        let pty = TerminalPty::spawn(child(image).size(80, 24), move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        let screen = TerminalScreen::new(24, 80, 50);
        let mut session = Self {
            pty,
            screen,
            events,
        };
        session.wait_for(Some("READY"), std::io::sink());
        session.pty.resize(64, 18).unwrap();
        session.screen.resize(18, 64);
        session
    }

    /// Keep processing terminal replies even when the client has detached.
    fn wait_for(&mut self, expected: Option<&str>, mut output: impl std::io::Write) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let event = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|e| panic!("waiting for {expected:?}: {e}"));
            match event {
                TerminalPtyEvent::Output(bytes) => {
                    self.screen.process_bytes(&bytes);
                    for response in self.screen.drain_responses() {
                        self.pty.write(&response).unwrap();
                    }
                    output.write_all(&bytes).unwrap();
                    if expected.is_some_and(|text| self.screen.snapshot().contains(text)) {
                        return;
                    }
                }
                TerminalPtyEvent::Exited(code) => {
                    assert_eq!(code, 0);
                    assert_eq!(expected, None);
                    return;
                }
                TerminalPtyEvent::Error(message) => panic!("{message}"),
            }
        }
    }
}

#[test]
fn native_pty_roundtrip() {
    let mut session = Session::start("");
    let modes = session.screen.key_modes();
    let key = KeyEvent::new(KeyCode::Char('k'), KeyMods::NONE);
    assert!(session.pty.send_key(key, modes).unwrap());
    session.pty.write(&encode_paste("-paste", modes)).unwrap();
    session.pty.write(b"\r").unwrap();
    session.wait_for(Some("ACK-k-paste-18 64"), std::io::sink());

    let screen = &mut session.screen;
    let visible = screen.text_lines(0, screen.total_text_lines());
    let mut attached = TerminalScreen::new(18, 64, 50);
    attached.process_bytes(&screen.export_replay_bytes());
    assert_eq!(attached.text_lines(0, attached.total_text_lines()), visible);
    session.screen = attached;
    session.pty.write(b"again\r").unwrap();
    session.wait_for(Some("DONE-again"), std::io::sink());
    session.wait_for(None, std::io::sink());
}

#[cfg(unix)]
#[test]
fn line_input_follows_the_program_on_the_terminal() {
    let (sender, receiver) = mpsc::channel();
    let pty = TerminalPty::spawn(
        TerminalPtyConfig::new("/bin/sh")
            .arg("-c")
            .arg("printf A; read _; stty -icanon; printf B; sleep 5"),
        move |event| {
            if let TerminalPtyEvent::Output(bytes) = event {
                let _ = sender.send(bytes);
            }
        },
    )
    .expect("spawn");
    let wait_for = |marker: u8| {
        while !receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("output")
            .contains(&marker)
        {}
    };

    wait_for(b'A');
    assert_eq!(pty.line_input(), Some(true));
    pty.write(b"\n").expect("write");
    wait_for(b'B');
    assert_eq!(pty.line_input(), Some(false));
    pty.kill().expect("kill");
    assert_eq!(pty.line_input(), None);
}

#[cfg(feature = "terminal-images")]
mod reconnect;
