//! Exercise the real host transport, including ConPTY on Windows.
use super::super::{TerminalEngineKind, TerminalScreen, encode_paste};
use super::{TerminalPty, TerminalPtyConfig, TerminalPtyEvent};
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(unix)]
fn child() -> TerminalPtyConfig {
    TerminalPtyConfig::new("/bin/sh").arg("-c").arg(
        r#"printf 'READY\n'
           IFS= read -r line
           printf 'ACK-%s-%s\n' "$line" "$(stty size)"
           IFS= read -r line
           printf 'DONE-%s\n' "$line""#,
    )
}

#[cfg(windows)]
fn child() -> TerminalPtyConfig {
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

#[test]
fn native_pty_roundtrip() {
    let (tx, rx) = mpsc::channel();
    let pty = TerminalPty::spawn(child().size(80, 24), move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 24, 80, 50);
    let mut expected = "READY";
    loop {
        let event = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e| panic!("waiting for {expected}: {e}"));
        match event {
            TerminalPtyEvent::Output(bytes) => {
                screen.process_bytes(&bytes);
                for response in screen.drain_responses() {
                    pty.write(&response).unwrap();
                }
            }
            TerminalPtyEvent::Exited(code) => {
                assert_eq!(code, 0);
                assert_eq!(expected, "exit");
                break;
            }
            TerminalPtyEvent::Error(message) => panic!("{message}"),
        }
        let visible = screen.text_lines(0, screen.total_text_lines());
        if !visible.iter().any(|line| line.contains(expected)) {
            continue;
        }
        match expected {
            "READY" => {
                pty.resize(64, 18).unwrap();
                screen.resize(18, 64);
                let modes = screen.key_modes();
                let key = KeyEvent::new(KeyCode::Char('k'), KeyMods::NONE);
                assert!(pty.send_key(key, modes).unwrap());
                pty.write(&encode_paste("-paste", modes)).unwrap();
                pty.write(b"\r").unwrap();
                expected = "ACK-k-paste-18 64";
            }
            "ACK-k-paste-18 64" => {
                // Reattach a fresh screen mid-session, then keep reading from the same PTY.
                let mut attached =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, 18, 64, 50);
                attached.process_bytes(&screen.export_replay_bytes());
                assert_eq!(attached.text_lines(0, attached.total_text_lines()), visible);
                screen = attached;
                pty.write(b"again\r").unwrap();
                expected = "DONE-again";
            }
            _ => expected = "exit",
        }
    }
}
