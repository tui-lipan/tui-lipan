//! One mounted Rust component per language process. Only values cross the pipes.

use std::cell::RefCell;
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tui_lipan::prelude::*;

use crate::view::{BridgeMsg, Event, Node, WidgetState};
use crate::{Error, Result, offscreen};

pub(crate) struct Peer {
    reader: Box<dyn BufRead>,
    writer: Box<dyn Write>,
    pub(crate) stopped: bool,
    pub(crate) failure: Option<Error>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Reply {
    View { root: Node, focus: Option<String> },
    Quit,
}

impl Peer {
    pub(crate) fn new(input: impl Read + 'static, output: impl Write + 'static) -> Self {
        Self {
            reader: Box::new(BufReader::new(input)),
            writer: Box::new(output),
            stopped: false,
            failure: None,
        }
    }

    pub(crate) fn read<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut line = Vec::new();
        (&mut self.reader)
            .take(1024 * 1024)
            .read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Err("peer disconnected or message exceeds 1 MiB".into());
        }
        Ok(serde_json::from_slice(&line)?)
    }

    pub(crate) fn send(&mut self, message: impl Serialize) -> Result<()> {
        let mut data = serde_json::to_vec(&message)?;
        data.push(b'\n');
        self.writer.write_all(&data)?;
        self.writer.flush()?;
        Ok(())
    }

    fn reply(&mut self) -> Result<Reply> {
        let reply = self.read()?;
        if let Reply::View { root, .. } = &reply {
            root.validate()?;
        }
        Ok(reply)
    }
}

pub(crate) struct Bridge {
    peer: Rc<RefCell<Peer>>,
    root: Node,
    state: WidgetState,
}

impl Bridge {
    pub(crate) fn mount(peer: &Rc<RefCell<Peer>>) -> Result<Self> {
        let Reply::View { root, focus: None } = peer.borrow_mut().reply()? else {
            return Err("expected an initial view".into());
        };
        let mut state = WidgetState::default();
        state.sync(&root);
        Ok(Self {
            peer: peer.clone(),
            root,
            state,
        })
    }

    fn dispatch_peer(&mut self, event: Event, ctx: &mut Context<Self>) -> Update {
        // Finish each edit before the next key, even within a burst of input.
        let mut peer = self.peer.borrow_mut();
        if peer.stopped {
            return Update::none();
        }
        match peer.send(event).and_then(|()| peer.reply()) {
            Ok(Reply::View { root, focus }) => {
                self.root = root;
                self.state.sync(&self.root);
                if let Some(id) = focus {
                    ctx.request_focus(id);
                }
                return Update::render();
            }
            Ok(Reply::Quit) => {}
            Err(error) => peer.failure = Some(error),
        }
        peer.stopped = true;
        ctx.quit();
        Update::none()
    }
}

impl Component for Bridge {
    type State = ();
    type Properties = ();
    type Message = BridgeMsg;

    fn create_state(&self, _: &()) {}

    fn view(&self, ctx: &Context<Self>) -> Element {
        let theme = ctx.theme_ref();
        self.root.element(ctx.link(), &self.state, &theme)
    }

    fn update(&mut self, msg: BridgeMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            BridgeMsg::Peer(event) => self.dispatch_peer(event, ctx),
            BridgeMsg::SelectToggle { id, open } => {
                self.state.set_select_open(id, open);
                Update::render()
            }
            BridgeMsg::NumberEdit { id, event } => match self.state.apply_number(id, event) {
                Some(peer_event) => self.dispatch_peer(peer_event, ctx),
                None => Update::render(),
            },
            BridgeMsg::Ignore => Update::none(),
        }
    }
}

fn terminal(mut command: Command) -> Result<()> {
    let mut child = command
        .env("LIPAN_BRIDGE_NATIVE", "1")
        .env("LIPAN_BRIDGE_VERSION", env!("CARGO_PKG_VERSION"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> Result<()> {
        let peer = Rc::new(RefCell::new(Peer::new(
            child.stdout.take().ok_or("missing child stdout")?,
            child.stdin.take().ok_or("missing child stdin")?,
        )));
        App::new().mouse(true).mount(Bridge::mount(&peer)?).run()?;
        if let Some(error) = peer.borrow_mut().failure.take() {
            return Err(error);
        }
        Ok(())
    })();
    // Closing both pipes ends run() in the binding on normal terminal exit.
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(format!("component exited with {status}").into());
    }
    Ok(())
}

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|mode| mode.to_str()) {
        Some("--version" | "-V") => {
            println!("lipan-bridge {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("run") => {
            let mut command = Command::new(args.next().ok_or("missing component command")?);
            command.args(args);
            terminal(command)
        }
        Some("offscreen") => offscreen::serve(),
        _ => Err("usage: lipan-bridge run PROGRAM [ARGS...] | offscreen | --version".into()),
    }
}

pub(crate) fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lipan-bridge: {error}");
            ExitCode::FAILURE
        }
    }
}
