//! Run with `cargo run --example motion -- full`, `reduced` or `off`.
use tui_lipan::MotionPreference;
use tui_lipan::prelude::*;

struct Transfer;

impl Component for Transfer {
    type Properties = ();
    type State = bool;
    type Message = ();

    fn create_state(&self, _: &()) -> bool {
        true
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = !ctx.state;
        if !ctx.state {
            ctx.toast().push(Toast::new("Backup complete"));
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char(' ') => KeyUpdate::handled(self.update((), ctx)),
            KeyCode::Char('q') | KeyCode::Esc => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let running = ctx.state;
        let status: Element = if running {
            Spinner::new()
                .frames(["·", "··", "···"])
                .label("Backing up")
                .into()
        } else {
            Text::new("✓   Backup complete").into()
        };
        ui! {
            VStack::new().padding(1).gap(1) => {
                Text::new(format!("Motion   {:?}", ctx.motion())).style(Style::new().bold()),
                Animated::new(status)
                    .duration(400)
                    .fg(if running { Color::Cyan } else { Color::Green }),
                Animated::new(
                        Text::new("photos / summer / sunset-at-the-lake.jpg")
                            .width(Length::Px(28))
                            .overflow(Overflow::Ellipsis)
                            .marquee(true),
                    )
                    .visibility(running, VisibilityAnimation::new())
                    .collapse_visibility(true),
                Text::new("Space  Finish or restart    q  Quit"),
            }
        }
    }
}

fn main() -> Result<()> {
    let motion = match std::env::args().nth(1).as_deref() {
        Some("off") => MotionPreference::Off,
        Some("reduced") => MotionPreference::Reduced,
        _ => MotionPreference::Full,
    };
    App::new().motion(motion).mount(Transfer).run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::TestBackend;

    #[test]
    fn motion_preference_keeps_backup_status_through_keyboard_changes() {
        for motion in [MotionPreference::Reduced, MotionPreference::Off] {
            let mut backend = TestBackend::new_with_app(App::new().motion(motion), Transfer, ());
            let space = KeyEvent::new(KeyCode::Char(' '), KeyMods::NONE);
            let start = backend.capture_frame().plain_text();
            assert!(
                start.contains("·   Backing up") && start.contains("photos"),
                "{start}"
            );
            assert!(backend.send_key(space).unwrap());
            let done = backend.capture_frame().plain_text();
            assert!(
                done.contains("✓   Backup complete") && !done.contains("photos"),
                "{done}"
            );
            assert!(backend.send_key(space).unwrap());
            let restarted = backend.capture_frame().plain_text();
            assert!(
                restarted.contains("Backing up") && restarted.contains("photos"),
                "{restarted}"
            );
        }
    }
}
