//! An OpenSSH forced command. Run locally in a TTY or see docs/hosting.md.
//! No network listener, child shell, client-supplied arguments or persistent state.

use std::io::{self, IsTerminal};
use std::process::ExitCode;

use tui_lipan::UserKeymapPolicy;
use tui_lipan::prelude::*;

struct Session;

impl Component for Session {
    type Properties = ();
    type State = u32;
    type Message = ();

    fn create_state(&self, _: &()) -> u32 {
        0
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = ctx.state.saturating_add(1);
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Enter => ctx.link().send(()),
            KeyCode::Char('q') | KeyCode::Esc => ctx.quit(),
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let size = ctx.viewport();
        let instructions = if size.w >= 48 {
            "Enter to count   q or Esc to disconnect"
        } else {
            "Enter +1   q quit"
        };
        Frame::new()
            .border(true)
            .title("Session counter")
            .padding((0, 1))
            .child(
                VStack::new()
                    .child(Text::new(format!("Count  {}", ctx.state)))
                    .child(Text::new(instructions))
                    .child(Text::new(format!("{} x {} cells", size.w, size.h))),
            )
            .into()
    }
}

fn main() -> ExitCode {
    // Reject exec and subsystem requests before putting the terminal into raw mode.
    if std::env::var_os("SSH_ORIGINAL_COMMAND").is_some() || std::env::args_os().len() != 1 {
        eprintln!("This account accepts interactive sessions only.");
        return ExitCode::FAILURE;
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!("A terminal is required. Connect with ssh -t.");
        return ExitCode::FAILURE;
    }

    match App::new()
        .user_keymap_policy(UserKeymapPolicy::Disabled)
        .mouse(false)
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..Default::default()
        })
        .mount(Session)
        .run()
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Session failed. {error}");
            ExitCode::FAILURE
        }
    }
}
