//! Manual PTY lifecycle. The child is another copy of this example, so the demo
//! needs no shell, user startup files or external programs.

use tui_lipan::ManagedTerminalHandle;
use tui_lipan::prelude::*;

struct Demo(TerminalPtyConfig);

#[derive(Default)]
struct State {
    control: Option<ManagedTerminalHandle>,
    status: Option<ManagedTerminalStatus>,
}

enum Msg {
    Mounted(ManagedTerminalHandle),
    Status(ManagedTerminalStatus),
    Launch,
    Quit,
}

impl Component for Demo {
    type State = State;
    type Message = Msg;
    type Properties = ();

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn update(&mut self, message: Msg, ctx: &mut Context<Self>) -> Update {
        match message {
            Msg::Mounted(handle) => {
                ctx.state.control = Some(handle);
                ctx.request_focus("launch");
            }
            Msg::Status(status) => {
                if matches!(
                    status,
                    ManagedTerminalStatus::Exited(_) | ManagedTerminalStatus::Error(_)
                ) {
                    ctx.request_focus("launch");
                }
                ctx.state.status = Some(status);
            }
            Msg::Launch => {
                if let Some(handle) = &ctx.state.control {
                    if ctx.state.status == Some(ManagedTerminalStatus::Ready) {
                        handle.restart();
                    } else {
                        handle.start();
                    }
                }
            }
            Msg::Quit => ctx.quit(),
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        use ManagedTerminalStatus::*;
        let (action, label) = match &ctx.state.status {
            None => ("Start", "Idle".to_owned()),
            Some(Starting) => ("Start", "Starting".to_owned()),
            Some(Ready) => ("Restart", "Ready".to_owned()),
            Some(Exited(code)) => ("Start", format!("Exited ({code})")),
            Some(Error(_)) => ("Retry", "Failed".to_owned()),
        };

        // Choose Native when it is compiled in alongside Alacritty.
        #[cfg(feature = "terminal-rust")]
        let engine = TerminalEngineKind::Native;
        #[cfg(not(feature = "terminal-rust"))]
        let engine = TerminalEngineKind::default();

        let terminal = ManagedTerminal::new()
            .auto_start(false)
            .config(self.0.clone())
            .engine(engine)
            .on_handle(ctx.link().callback(Msg::Mounted))
            .on_status(ctx.link().callback(Msg::Status));

        VStack::new()
            .child(
                HStack::new()
                    .height(Length::Auto)
                    .gap(1)
                    .child(
                        Button::new(action)
                            .on_click(ctx.link().callback(|_| Msg::Launch))
                            .key("launch"),
                    )
                    .child(Button::new("Quit").on_click(ctx.link().callback(|_| Msg::Quit))),
            )
            .child(
                Frame::new()
                    .border(true)
                    .title(format!("{engine:?}"))
                    .footer_left(label)
                    .child(terminal),
            )
            .into()
    }
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--child")) {
        println!(
            "Child {}. Focus this pane and press Enter to finish.",
            std::process::id()
        );
        std::io::stdin().read_line(&mut String::new())?;
        println!("Finished.");
        return Ok(());
    }

    let executable = std::env::current_exe()?;
    let config = TerminalPtyConfig::new(executable.to_string_lossy().into_owned()).arg("--child");
    App::new().mount(Demo(config)).run()
}
