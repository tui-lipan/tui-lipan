use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{TerminalKeyPolicy, UserKeymapPolicy};

use super::wire::{self, Packet};

pub fn connect(name: &str, executable: &str) -> io::Result<UnixStream> {
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(io::Error::other(
            "Use 1–32 letters, digits, underscores or hyphens.",
        ));
    }
    let path = Path::new(executable);
    if !path.is_absolute() || !path.is_file() || path.metadata()?.mode() & 0o111 == 0 {
        return Err(io::Error::other("Use an absolute executable path."));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("HOME is unset"))?;
    let dir = Path::new(&home).join(".lipan-sessions");
    if !dir.is_absolute() {
        return Err(io::Error::other("Expected an absolute HOME."));
    }
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let meta = dir.symlink_metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other(
            "Expected a private ~/.lipan-sessions owned by this user.",
        ));
    }

    // Serialize the short connect-or-create step, including stale socket
    // removal. The server inherits a listening socket with our client queued.
    let lock = File::open(&dir)?;
    lock.lock()?;
    let address = dir.join(name);
    match UnixStream::connect(&address) {
        Ok(stream) => return Ok(stream),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e)
            if e.kind() == ErrorKind::ConnectionRefused
                && address.symlink_metadata()?.file_type().is_socket() =>
        {
            fs::remove_file(&address)?
        }
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(&address)?;
    let stream = UnixStream::connect(&address)?;
    Command::new(std::env::current_exe()?)
        .args(["--serve", executable])
        .stdin(Stdio::from(OwnedFd::from(listener)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(stream)
}

pub fn run(socket: UnixStream) -> std::result::Result<(), Box<dyn std::error::Error>> {
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let failed = Rc::new(Cell::new(false));
    App::new()
        .focus_policy(FocusPolicy::Auto)
        .terminal_key_policy(TerminalKeyPolicy::TerminalOnly)
        .user_keymap_policy(UserKeymapPolicy::Disabled)
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..Default::default()
        })
        .mount(Client {
            socket,
            failed: Rc::clone(&failed),
        })
        .run()?;
    if failed.get() {
        return Err("Application failed or could not start.".into());
    }
    Ok(())
}

struct Client {
    socket: UnixStream,
    failed: Rc<Cell<bool>>,
}

enum Msg {
    Input(TerminalInputEvent),
    Mouse(Vec<u8>),
    Resize(TerminalViewport),
    Output(Packet, mpsc::Sender<()>),
    End,
}

impl Component for Client {
    type Properties = ();
    type State = Rc<RefCell<TerminalScreen>>;
    type Message = Msg;

    fn create_state(&self, _: &()) -> Self::State {
        Rc::new(RefCell::new(TerminalScreen::new(1, 1, 0)))
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let viewport = ctx.viewport();
        ctx.link().send(Msg::Resize(TerminalViewport {
            cols: viewport.w,
            rows: viewport.h,
        }));
        let reader = self.socket.try_clone();
        Update::command_only(ctx.link().command(move |link| {
            if let Ok(stream) = reader {
                while let Ok(packet) = wire::read(&stream) {
                    // Limit queued output to one packet, even for slow SSH links.
                    let (ack, done) = mpsc::channel();
                    link.send(Msg::Output(packet, ack));
                    if done.recv().is_err() {
                        return;
                    }
                }
            }
            link.send(Msg::End);
        }))
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let result = match msg {
            Msg::Input(input) => {
                if input
                    .key
                    .is_some_and(|key| key.mods.ctrl && key.code == KeyCode::Char('g'))
                {
                    ctx.quit();
                    return Update::none();
                }
                wire::send(&self.socket, &input.bytes)
            }
            Msg::Mouse(bytes) => wire::send(&self.socket, &bytes),
            Msg::Resize(size) => wire::resize(&self.socket, size),
            Msg::Output(packet, ack) => {
                match packet {
                    Packet::Failed => {
                        self.failed.set(true);
                        ctx.quit();
                        return Update::none();
                    }
                    Packet::Size(size) => ctx.state.borrow_mut().resize(size.rows, size.cols),
                    Packet::Data(data) => {
                        // Only the server answers queries, even while detached.
                        let _ = super::feed(&mut ctx.state.borrow_mut(), &data);
                    }
                }
                let _ = ack.send(());
                return Update::terminal_paint();
            }
            Msg::End => {
                ctx.quit();
                return Update::none();
            }
        };
        if result.is_err() {
            ctx.quit();
        }
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Terminal::new()
            .screen(Rc::clone(&ctx.state))
            .border(false)
            .scrollbar(false)
            .on_resize(ctx.link().callback(Msg::Resize))
            .on_input(ctx.link().callback(Msg::Input))
            .on_mouse_forward(ctx.link().callback(Msg::Mouse))
            .into()
    }

    fn unmount(&mut self, _: &mut Context<Self>) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}
