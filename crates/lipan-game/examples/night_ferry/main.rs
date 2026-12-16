//! Night Ferry. Run with `cargo run -p lipan-game --example night_ferry`.

mod chart;
#[cfg(test)]
mod tests;

use std::time::Duration;

use lipan_game::{Bounds, FixedStep, Point};
use tui_lipan::KeyEventKind;
use tui_lipan::prelude::*;

use chart::Chart;

const START: Point = Point::new(8, 16);
const LIGHTS: [Point; 3] = [Point::new(26, 16), Point::new(50, 7), Point::new(76, 24)];
const PORT: Point = Point::new(96, 12);
const STEP: Duration = Duration::from_millis(200);
const FOG_TICK: u32 = 450;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Sailing,
    Paused,
    Docked,
    Fog,
}

struct Voyage {
    phase: Phase,
    boat: Point,
    lights: Vec<Point>,
    grounded: bool,
    calm: bool,
    ticks: u32,
    clock: FixedStep,
    last: Duration,
}

impl Voyage {
    fn new(calm: bool) -> Self {
        Self {
            phase: Phase::Ready,
            boat: START,
            lights: LIGHTS.to_vec(),
            grounded: false,
            calm,
            ticks: 0,
            clock: FixedStep::new(STEP, 5).unwrap(),
            last: Duration::ZERO,
        }
    }

    fn running(&self) -> bool {
        self.phase == Phase::Sailing && !self.calm
    }

    fn advance_to(&mut self, now: Duration) {
        if self.running() {
            self.ticks += self.clock.advance(now.saturating_sub(self.last));
            if self.ticks >= FOG_TICK {
                self.phase = Phase::Fog;
            }
        }
        self.last = now;
    }

    fn sail(&mut self, chart: &Chart, delta: Point) {
        if !matches!(self.phase, Phase::Ready | Phase::Sailing) {
            return;
        }
        self.phase = Phase::Sailing;
        let hull = Bounds::new(Point::new(self.boat.x - 2, self.boat.y - 1), 5, 3);
        let moved = chart.map.slide(hull, delta, |tile| tile.is_land());
        self.grounded = moved == hull;
        self.boat = Point::new(moved.origin.x + 2, moved.origin.y + 1);
        self.lights.retain(|light| !moved.contains(*light));
        if self.lights.is_empty() && moved.contains(PORT) {
            self.phase = Phase::Docked;
        }
    }

    fn bearing(&self) -> String {
        let target = self
            .lights
            .iter()
            .min_by_key(|p| self.boat.x.abs_diff(p.x) + 2 * self.boat.y.abs_diff(p.y))
            .unwrap_or(&PORT);
        let dx = target.x - self.boat.x;
        let dy = target.y - self.boat.y;
        let mut parts = vec![];
        if dx != 0 {
            parts.push(format!(
                "{}{}",
                dx.unsigned_abs().div_ceil(2),
                if dx > 0 { 'E' } else { 'W' }
            ));
        }
        if dy != 0 {
            parts.push(format!("{}{}", dy.abs(), if dy > 0 { 'S' } else { 'N' }));
        }
        parts.join(" ")
    }

    fn status(&self) -> &'static str {
        match self.phase {
            Phase::Paused => "Paused / P to resume",
            Phase::Docked => "Home safe! R to replay",
            Phase::Fog => "Lost in fog! R to retry",
            _ if self.grounded => "Blocked / turn",
            _ if self.lights.is_empty() => "Dock at the tower",
            _ => "Gather lights (*)",
        }
    }
}

struct NightFerry {
    chart: Chart,
}

struct State {
    voyage: Voyage,
    // At most one wakeup, even when a restart or pause races a timer.
    pending: bool,
}

struct Tick;

enum Action {
    Sail(Point),
    Restart,
    ToggleMode,
    Pause,
}

fn refresh(ctx: &mut Context<NightFerry>) -> Update {
    let voyage = &ctx.state.voyage;
    if !voyage.running() || ctx.state.pending {
        return Update::render();
    }
    let delay = voyage.clock.until_next();
    ctx.state.pending = true;
    Update::render_with_command(ctx.link().command_after(delay, |link| link.send(Tick)))
}

fn too_small(view: Rect) -> bool {
    view.w < 32 || view.h < 10
}

fn pause(ctx: &mut Context<NightFerry>) -> Update {
    if ctx.state.voyage.phase != Phase::Sailing {
        return Update::none();
    }
    let now = ctx.elapsed();
    let game = &mut ctx.state.voyage;
    game.advance_to(now);
    if game.phase == Phase::Sailing {
        game.phase = Phase::Paused;
    }
    Update::render()
}

impl Component for NightFerry {
    type Properties = ();
    type State = State;
    type Message = Tick;

    fn create_state(&self, _: &()) -> State {
        State {
            voyage: Voyage::new(false),
            pending: false,
        }
    }

    fn update(&mut self, _: Tick, ctx: &mut Context<Self>) -> Update {
        ctx.state.pending = false;
        if !ctx.state.voyage.running() {
            return Update::none();
        }
        let now = ctx.elapsed();
        ctx.state.voyage.advance_to(now);
        refresh(ctx)
    }

    fn on_window_focus_changed(&mut self, focused: bool, ctx: &mut Context<Self>) -> Update {
        if !focused {
            return pause(ctx);
        }
        Update::none()
    }

    fn on_viewport_changed(&mut self, view: Rect, ctx: &mut Context<Self>) -> Update {
        if too_small(view) {
            return pause(ctx);
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if !key.mods.is_empty() || !key.is_dispatched() {
            return KeyUpdate::unhandled(Update::none());
        }
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        if too_small(ctx.viewport()) {
            return KeyUpdate::unhandled(Update::none());
        }
        let pressed = key.kind == KeyEventKind::Press;
        let action = match key.code {
            KeyCode::Up | KeyCode::Char('w') => Action::Sail(Point::new(0, -1)),
            KeyCode::Down | KeyCode::Char('s') => Action::Sail(Point::new(0, 1)),
            KeyCode::Left | KeyCode::Char('a') => Action::Sail(Point::new(-2, 0)),
            KeyCode::Right | KeyCode::Char('d') => Action::Sail(Point::new(2, 0)),
            KeyCode::Char('p' | ' ') if pressed => Action::Pause,
            KeyCode::Char('r') if pressed => Action::Restart,
            KeyCode::Char('m') if pressed => Action::ToggleMode,
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        let now = ctx.elapsed();
        let game = &mut ctx.state.voyage;
        game.advance_to(now);
        match action {
            Action::Sail(delta) => game.sail(&self.chart, delta),
            Action::Restart => *game = Voyage::new(game.calm),
            Action::ToggleMode => game.calm = !game.calm,
            Action::Pause => {
                game.phase = match game.phase {
                    Phase::Paused => Phase::Sailing,
                    Phase::Sailing => Phase::Paused,
                    other => other,
                };
            }
        }
        KeyUpdate::handled(refresh(ctx))
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.chart.view(&ctx.state.voyage, ctx.viewport())
    }
}

fn main() -> Result<()> {
    App::new()
        .mount(NightFerry {
            chart: Chart::new(),
        })
        .run()
}
