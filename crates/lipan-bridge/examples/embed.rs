//! Host `tui-lipan` app with a local text input and one embedded extension surface.
//!
//! Run from the workspace root:
//!   cargo run -p lipan-bridge --example embed

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use lipan_bridge::embed::{
    ExtensionProcess, HostMessage, Init, ProcessEvent, RemoteSurface, RemoteSurfaceProps,
    SurfaceEvent, SurfaceView,
};
use serde_json::json;
use tui_lipan::prelude::*;

struct EmbedHost {
    script: PathBuf,
}

enum HostMsg {
    Spawned(std::result::Result<ExtensionProcess, String>),
    Process(ProcessEvent),
    SurfaceEvent(SurfaceEvent),
    DraftChanged(Arc<str>),
    DraftSubmitted(Arc<str>),
    Quit,
}

struct HostState {
    process: Option<ExtensionProcess>,
    surface: Option<(Arc<str>, Arc<SurfaceView>)>,
    draft: Arc<str>,
    status: String,
    last_message: String,
}

impl Component for EmbedHost {
    type Message = HostMsg;
    type Properties = ();
    type State = HostState;

    fn create_state(&self, _: &()) -> Self::State {
        HostState {
            process: None,
            surface: None,
            draft: Arc::from(""),
            status: "Starting extension...".into(),
            last_message: "None yet".into(),
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let script = self.script.clone();
        Update::command_only(ctx.link().command(move |link| {
            let mut cmd = Command::new("node");
            cmd.arg(&script);
            let init = Init {
                host: "embed-example".into(),
                host_version: env!("CARGO_PKG_VERSION").into(),
                settings: json!({}),
            };
            let event_link = Mutex::new(link.clone());
            let spawned = ExtensionProcess::spawn(cmd, init, move |event| {
                event_link
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .send(HostMsg::Process(event));
            })
            .map_err(|err| err.to_string());
            link.send(HostMsg::Spawned(spawned));
        }))
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Char('q') && key.mods.ctrl {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let link = ctx.link();
        let theme = ctx.theme_ref();
        let mut root = VStack::new()
            .gap(1)
            .padding(1)
            .child(Text::new("Embedded extension host (Ctrl+Q to quit)").style(Style::new().bold()))
            .child(
                Input::new(ctx.state.draft.clone())
                    .placeholder("Type a note and press Enter to send to the extension...")
                    .on_change(link.callback(|e: InputEvent| HostMsg::DraftChanged(e.value)))
                    .on_submit(link.callback(|e: InputEvent| HostMsg::DraftSubmitted(e.value))),
            )
            .child(
                Text::new(format!(
                    "Status: {} | Last message: {}",
                    ctx.state.status, ctx.state.last_message
                ))
                .style(theme.muted),
            );

        if let Some((surface, view)) = &ctx.state.surface {
            root = root.child(
                tui_lipan::child(
                    || RemoteSurface,
                    RemoteSurfaceProps {
                        surface: surface.clone(),
                        scope: surface.clone(),
                        view: view.clone(),
                        on_event: link.callback(HostMsg::SurfaceEvent),
                    },
                )
                .key(format!("surface:{surface}")),
            );
        }

        root.child(Button::new("Quit").on_click(link.callback(|_| HostMsg::Quit)))
            .into()
    }

    fn update(&mut self, msg: HostMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            HostMsg::Spawned(Ok(proc)) => {
                ctx.state.process = Some(proc);
                Update::none()
            }
            HostMsg::Spawned(Err(err)) => {
                ctx.state.status = format!("Failed to start: {err}");
                Update::render()
            }
            HostMsg::Process(event) => match event {
                ProcessEvent::Ready => {
                    ctx.state.status = "Ready".into();
                    Update::render()
                }
                ProcessEvent::View { surface, view } => {
                    ctx.state.surface = view.map(|v| (surface, v));
                    Update::render()
                }
                ProcessEvent::Message { name, data } => {
                    ctx.state.last_message = format!("{name}: {data}");
                    Update::render()
                }
                ProcessEvent::Stderr(line) => {
                    ctx.state.last_message = format!("stderr: {line}");
                    Update::render()
                }
                ProcessEvent::Exited { error } => {
                    ctx.state.process = None;
                    ctx.state.status = match error {
                        Some(err) => format!("Exited with error: {err}"),
                        None => "Exited".into(),
                    };
                    Update::render()
                }
                _ => Update::none(),
            },
            HostMsg::SurfaceEvent(event) => {
                if let Some(proc) = &ctx.state.process
                    && let Err(err) = proc.send(HostMessage::View(event))
                {
                    ctx.state.status = format!("Send error: {err}");
                    return Update::render();
                }
                Update::none()
            }
            HostMsg::DraftChanged(value) => {
                ctx.state.draft = value;
                Update::render()
            }
            HostMsg::DraftSubmitted(value) => {
                ctx.state.draft = Arc::from("");
                if let Some(proc) = &ctx.state.process
                    && let Err(err) = proc.send(HostMessage::Message {
                        name: "note".into(),
                        data: json!({ "text": value.as_ref() }),
                    })
                {
                    ctx.state.status = format!("Send error: {err}");
                }
                Update::render()
            }
            HostMsg::Quit => {
                ctx.quit();
                Update::none()
            }
        }
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/clock.mjs");
    App::new().mouse(true).mount(EmbedHost { script }).run()?;
    Ok(())
}
