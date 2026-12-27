//! One PTY and one authoritative screen survive changes of SSH client.

use std::io;
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use tui_lipan::{TerminalPty, TerminalPtyConfig, TerminalPtyEvent, TerminalScreen};

use super::wire::{self, Packet};

enum Event {
    Connect(UnixStream),
    Input(Arc<UnixStream>, Option<Packet>),
    Pty(TerminalPtyEvent),
}

struct Client {
    socket: Arc<UnixStream>,
    ready: bool,
    seeded: bool,
}

impl Client {
    fn new(socket: UnixStream, events: mpsc::SyncSender<Event>) -> io::Result<Self> {
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let socket = Arc::new(socket);
        let reader = Arc::clone(&socket);
        std::thread::spawn(move || {
            while let Ok(packet) = wire::read(&*reader) {
                if events
                    .send(Event::Input(Arc::clone(&reader), Some(packet)))
                    .is_err()
                {
                    return;
                }
            }
            let _ = events.send(Event::Input(reader, None));
        });
        Ok(Self {
            socket,
            ready: false,
            seeded: false,
        })
    }

    fn present(&mut self, screen: &mut TerminalScreen, bytes: &[u8]) -> io::Result<()> {
        if self.seeded {
            wire::send(&*self.socket, bytes)?;
        } else if self.ready && !screen.replay_pending() {
            wire::send(&*self.socket, &screen.export_replay_bytes())?;
            self.seeded = true;
        }
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

pub fn run(executable: &str) -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: setsid has no arguments. Run before starting any threads so
    // the SSH terminal can go away without hanging up the PTY owner.
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error().into());
    }
    let listener = UnixListener::from(io::stdin().as_fd().try_clone_to_owned()?);
    let path = listener.local_addr()?.as_pathname().map(ToOwned::to_owned);
    let (events, inbox) = mpsc::sync_channel(16);
    let tx = events.clone();
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            if tx.send(Event::Connect(socket)).is_err() {
                break;
            }
        }
    });
    let mut active = None;
    let result = serve(executable, events, inbox, &mut active);
    // Unlink before the final client gets EOF, so an immediate restart
    // cannot attach to the dying process.
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
    if result.is_err()
        && let Some(client) = active
    {
        let _ = wire::failed(&*client.socket);
    }
    result
}

fn serve(
    executable: &str,
    events: mpsc::SyncSender<Event>,
    inbox: mpsc::Receiver<Event>,
    active: &mut Option<Client>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut pty: Option<TerminalPty> = None;
    let mut screen = TerminalScreen::new(1, 1, 0);
    // Close the channel before dropping a PTY whose reader may be waiting to send.
    let receiver = inbox;
    while let Ok(event) = receiver.recv() {
        match event {
            Event::Connect(socket) => {
                *active = Some(Client::new(socket, events.clone())?);
            }
            Event::Input(source, packet) => {
                let Some(client) = active.as_mut() else {
                    continue;
                };
                // A former client can still have input queued after takeover.
                if !Arc::ptr_eq(&source, &client.socket) {
                    continue;
                }
                match packet {
                    Some(Packet::Size(size)) => {
                        if let Some(pty) = &pty {
                            pty.resize(size.cols, size.rows)?;
                        } else {
                            let config = TerminalPtyConfig::new(executable)
                                .size(size.cols, size.rows)
                                .flow_control(false)
                                .env_remove("SSH_TTY");
                            let tx = events.clone();
                            pty = Some(TerminalPty::spawn(config, move |event| {
                                let _ = tx.send(Event::Pty(event));
                            })?);
                        }
                        screen.resize(size.rows, size.cols);
                        client.ready = true;
                        if wire::resize(&*source, size).is_err()
                            || client.present(&mut screen, &[]).is_err()
                        {
                            *active = None;
                        }
                    }
                    Some(Packet::Data(data)) => {
                        if let Some(pty) = &pty {
                            pty.write(&data)?;
                        }
                    }
                    None | Some(Packet::Failed) => {
                        *active = None;
                        if pty.is_none() {
                            break;
                        }
                    }
                }
            }
            Event::Pty(TerminalPtyEvent::Output(bytes)) => {
                for reply in super::feed(&mut screen, &bytes) {
                    if let Some(pty) = &pty {
                        let _ = pty.write(&reply);
                    }
                }
                if let Some(client) = active.as_mut()
                    && client.present(&mut screen, &bytes).is_err()
                {
                    *active = None;
                }
            }
            Event::Pty(TerminalPtyEvent::Exited(0)) => break,
            Event::Pty(TerminalPtyEvent::Error(_) | TerminalPtyEvent::Exited(_)) => {
                return Err("Application failed.".into());
            }
        }
    }
    Ok(())
}
