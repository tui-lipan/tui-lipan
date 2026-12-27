//! Reconnect to a full-screen application on a personal Unix account.
//! OpenSSH owns authentication and transport. See docs/hosting.md.

#[cfg(unix)]
mod client;
#[cfg(unix)]
mod server;
#[cfg(unix)]
mod wire;

#[cfg(not(unix))]
fn main() {
    eprintln!("This example requires a Unix host.");
}

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, io::IsTerminal};

    if env::var_os("SSH_ORIGINAL_COMMAND").is_some() {
        return Err("Use a personal shell account, never ForceCommand.".into());
    }
    let args: Vec<_> = env::args().skip(1).collect();
    if let [mode, executable] = &args[..]
        && mode == "--serve"
    {
        return server::run(executable);
    }
    let [name, executable] = &args[..] else {
        return Err("Usage: ssh_resume NAME /absolute/path/to/app".into());
    };
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("A terminal is required. Connect with ssh -t.".into());
    }
    let socket = client::connect(name, executable)?;
    client::run(socket)
}

#[cfg(unix)]
fn feed(screen: &mut tui_lipan::TerminalScreen, bytes: &[u8]) -> Vec<Vec<u8>> {
    screen.process_bytes(bytes);
    screen.drain_clipboard_events();
    screen.drain_semantic_events();
    screen.drain_responses()
}
