//! Atlas Harbor — demonstrates Tiled JSON map import, sprite atlas slicing,
//! tick-indexed input recording/replay, and explicit gamepad mapping (including
//! optional live Linux `/dev/input/js*` reading via `--gamepad <path>`).
//!
//! Run with:
//! `cargo run -p lipan-game --example atlas_harbor`
//!
//! Optional flags:
//! - `--gamepad <path>`  Read live 8-byte Linux `js_event` packets (e.g. `/dev/input/js0`).
//! - `--record <path>`   Save the recorded `lipan-replay v1` log on exit.
//! - `--replay <path>`   Play back a saved `lipan-replay v1` log from tick 0.

use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use lipan_game::{
    AtlasGrid, Bounds, Camera, FixedStep, GamepadButton, GamepadEvent, GamepadId, GamepadMap,
    GamepadState, InputRecorder, InputRecording, InputReplay, LINUX_JS_EVENT_SIZE, LinuxJsMapping,
    Playback, Point, Scene, Sprite, SpriteAtlas, SpriteClip, TileMap, TiledMap,
};
use tui_lipan::automation::{SemanticLive, SemanticRole};
use tui_lipan::prelude::*;
use tui_lipan::{AsciiCell, KeyEventKind};

const INK: Color = Color::rgb(10, 20, 36);
const PANEL: Color = Color::rgb(22, 42, 68);
const FOAM: Color = Color::rgb(224, 245, 245);
const MINT: Color = Color::rgb(90, 230, 198);
const GOLD: Color = Color::rgb(255, 214, 102);
const CORAL: Color = Color::rgb(255, 130, 112);

const STEP: Duration = Duration::from_millis(120);

/// Original 28x12 Tiled JSON map (16x16 tiles):
/// 1 = deep sea, 2 = shoal, 3 = breakwater, 4 = reef rock (0x8000_0004 = flipped rock).
const HARBOR_TILED_JSON: &str = r#"{
  "width": 28,
  "height": 12,
  "tilewidth": 16,
  "tileheight": 16,
  "layers": [
    {
      "name": "terrain",
      "type": "tilelayer",
      "visible": true,
      "width": 28,
      "height": 12,
      "data": [
        3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,
        3,1,1,1,1,1,2,2,2,2,1,1,1,1,1,1,1,1,1,1,1,1,2,2,2,2,1,3,
        3,1,1,1,1,1,2,1,1,2,1,1,1,1,1,1,1,1,1,1,1,1,2,1,1,2,1,3,
        3,1,1,1,1,1,2,2,2,2,1,1,1,1,1,1,1,1,1,1,1,1,2,2,2,2,1,3,
        3,1,1,1,1,1,1,1,1,1,1,2,2,2,2,2,2,1,1,1,1,1,1,1,1,1,1,3,
        3,1,1,1,1,1,1,1,1,1,1,2,4,2147483652,4,4,2,1,1,1,1,1,1,1,1,1,1,3,
        3,1,1,1,1,1,1,1,1,1,1,2,4,4,2147483652,4,2,1,1,1,1,1,1,1,1,1,1,3,
        3,1,1,1,1,1,1,1,1,1,1,2,2,2,2,2,2,1,1,1,1,1,1,1,1,1,1,3,
        3,1,1,1,1,1,1,1,1,1,1,1,2,2,2,1,1,1,1,1,1,1,1,1,1,1,1,3,
        3,1,1,1,1,1,1,1,1,1,1,2,2,1,2,2,1,1,1,1,1,1,1,1,1,1,1,3,
        3,1,1,1,1,1,1,1,1,1,1,1,2,2,2,1,1,1,1,1,1,1,1,1,1,1,1,3,
        3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3,3
      ]
    },
    {
      "name": "entities",
      "type": "objectgroup",
      "visible": true,
      "objects": [
        { "id": 1, "name": "spawn", "class": "player", "x": 48, "y": 80, "width": 16, "height": 16 },
        { "id": 2, "name": "north", "class": "beacon", "x": 128, "y": 32, "width": 16, "height": 16 },
        { "id": 3, "name": "south", "class": "beacon", "x": 208, "y": 144, "width": 16, "height": 16 },
        { "id": 4, "name": "east",  "class": "beacon", "x": 352, "y": 80, "width": 16, "height": 16 },
        { "id": 5, "name": "dock",  "class": "goal",   "x": 384, "y": 32, "width": 16, "height": 16 }
      ]
    }
  ]
}"#;

/// Single 17x7 ASCII sprite sheet sliced into a 3-frame beacon clip (top row,
/// 5x3 cells with 1-column `|` gutters) and named craft/dock regions (bottom band).
const HARBOR_ATLAS_TEXT: &str = "\
..+..|..o..|.....
.-*-.|.o*o.|..*..
..+..|..o..|.....
-----------------
.|>..|.[O].|*[#]*
/|\\..|.|#|.|.|#|.
\\=/..|/___\\|/___\\";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Terrain {
    Sea,
    Shoal,
    Breakwater,
    Rock { flipped: bool },
}

impl Terrain {
    fn is_solid(self) -> bool {
        matches!(self, Self::Breakwater | Self::Rock { .. })
    }

    fn paint(self, p: Point, tick: u64) -> AsciiCell {
        let wave = (p.x.unsigned_abs() as u64 * 7 + p.y.unsigned_abs() as u64 * 13 + tick) % 19;
        let (ch, fg, bg) = match self {
            Self::Sea => (
                if wave == 0 { '~' } else { ' ' },
                Color::rgb(68, 142, 174),
                Color::rgb(12, 46, 78),
            ),
            Self::Shoal => (
                if wave < 4 { '~' } else { '.' },
                MINT,
                Color::rgb(20, 96, 118),
            ),
            Self::Breakwater => ('#', Color::rgb(154, 168, 184), Color::rgb(46, 62, 82)),
            Self::Rock { flipped } => (
                if flipped { '\\' } else { '/' },
                Color::rgb(218, 190, 140),
                Color::rgb(96, 84, 68),
            ),
        };
        AsciiCell::new(ch).style(Style::new().fg(fg).bg(bg))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Up,
    Down,
    Left,
    Right,
    Pause,
    Restart,
    ToggleReplay,
}

impl Action {
    fn encode(self) -> String {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::Pause => "pause",
            Self::Restart => "restart",
            Self::ToggleReplay => "replay",
        }
        .to_owned()
    }

    fn decode(token: &str) -> Option<Self> {
        match token {
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "pause" => Some(Self::Pause),
            "restart" => Some(Self::Restart),
            "replay" => Some(Self::ToggleReplay),
            _ => None,
        }
    }

    fn is_recordable(self) -> bool {
        matches!(
            self,
            Self::Up | Self::Down | Self::Left | Self::Right | Self::Pause
        )
    }
}

struct HarborAssets {
    map: TileMap<Terrain>,
    spawn: Point,
    beacons: Vec<Point>,
    dock: Point,
    craft: Sprite,
    dock_sprite: Sprite,
    dock_lit: Sprite,
    beacon_clip: SpriteClip,
}

impl HarborAssets {
    fn load() -> Self {
        let tiled = TiledMap::from_json(HARBOR_TILED_JSON).expect("valid embedded Tiled JSON");
        let terrain_layer = tiled.tile_layer("terrain").expect("terrain tilelayer");
        let map = terrain_layer
            .to_tile_map(|_, gid| match gid.id() {
                1 => Some(Terrain::Sea),
                2 => Some(Terrain::Shoal),
                3 => Some(Terrain::Breakwater),
                4 => Some(Terrain::Rock {
                    flipped: gid.flip_h(),
                }),
                _ => None,
            })
            .expect("all embedded GIDs mapped");

        let entities = tiled
            .object_layer("entities")
            .expect("entities objectgroup");
        let spawn = tiled.object_cell(entities.find("spawn").expect("spawn object"));
        let dock = tiled.object_cell(entities.find("dock").expect("dock object"));
        let beacons = entities
            .by_kind("beacon")
            .map(|obj| tiled.object_cell(obj))
            .collect();

        let mut atlas = SpriteAtlas::from_text(HARBOR_ATLAS_TEXT, |ch| {
            let color = match ch {
                '.' => return None,
                '*' | '+' | 'o' | '-' | 'O' => GOLD,
                '>' | '=' | '#' => CORAL,
                _ => FOAM,
            };
            Some(AsciiCell::new(ch).style(Style::new().fg(color).bold()))
        })
        .expect("rectangular harbor atlas");

        let beacon_grid = AtlasGrid::new(5, 3).expect("non-zero grid").spacing(1, 0);
        let beacon_clip = atlas
            .clip_from_grid(
                beacon_grid,
                [((0, 0), STEP * 2), ((1, 0), STEP), ((2, 0), STEP * 2)],
                Playback::Loop,
            )
            .expect("valid beacon clip");

        assert!(atlas.define("craft", Bounds::new(Point::new(0, 4), 3, 3)));
        assert!(atlas.define("dock", Bounds::new(Point::new(6, 4), 5, 3)));
        assert!(atlas.define("dock_lit", Bounds::new(Point::new(12, 4), 5, 3)));

        Self {
            map,
            spawn,
            beacons,
            dock,
            craft: atlas.sprite("craft").expect("craft region"),
            dock_sprite: atlas.sprite("dock").expect("dock region"),
            dock_lit: atlas.sprite("dock_lit").expect("dock_lit region"),
            beacon_clip,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Ready,
    Active,
    Paused,
    Docked,
}

struct Simulation {
    phase: Phase,
    boat: Point,
    beacons: Vec<Point>,
    blocked: bool,
    tick: u64,
    clock: FixedStep,
    last: Duration,
}

impl Simulation {
    fn new(assets: &HarborAssets) -> Self {
        Self {
            phase: Phase::Ready,
            boat: assets.spawn,
            beacons: assets.beacons.clone(),
            blocked: false,
            tick: 0,
            clock: FixedStep::new(STEP, 5).unwrap(),
            last: Duration::ZERO,
        }
    }

    fn apply(&mut self, assets: &HarborAssets, action: Action) {
        match action {
            Action::Pause => {
                self.phase = match self.phase {
                    Phase::Active => Phase::Paused,
                    Phase::Paused => Phase::Active,
                    other => other,
                };
            }
            Action::Up | Action::Down | Action::Left | Action::Right => {
                if !matches!(self.phase, Phase::Ready | Phase::Active) {
                    return;
                }
                self.phase = Phase::Active;
                let delta = match action {
                    Action::Up => Point::new(0, -1),
                    Action::Down => Point::new(0, 1),
                    Action::Left => Point::new(-1, 0),
                    Action::Right => Point::new(1, 0),
                    _ => Point::default(),
                };
                let hull = Bounds::new(Point::new(self.boat.x - 1, self.boat.y - 1), 3, 3);
                let moved = assets.map.slide(hull, delta, |t| t.is_solid());
                self.blocked = moved == hull;
                self.boat = Point::new(moved.origin.x + 1, moved.origin.y + 1);
                self.beacons.retain(|b| !moved.contains(*b));
                if self.beacons.is_empty() && moved.contains(assets.dock) {
                    self.phase = Phase::Docked;
                }
            }
            Action::Restart | Action::ToggleReplay => {}
        }
    }
}

enum Msg {
    Tick,
    Gamepad(GamepadEvent),
    GamepadError(String),
}

struct AtlasHarbor {
    assets: HarborAssets,
    gamepad_path: Option<PathBuf>,
    record_out: Option<PathBuf>,
    initial_replay: Option<InputRecording<Action>>,
}

impl AtlasHarbor {
    fn new() -> Self {
        Self {
            assets: HarborAssets::load(),
            gamepad_path: None,
            record_out: None,
            initial_replay: None,
        }
    }
}

struct State {
    sim: Simulation,
    recorder: InputRecorder<Action>,
    last_recording: Option<InputRecording<Action>>,
    replay: Option<InputReplay<Action>>,
    gamepad_map: GamepadMap<Action>,
    gamepad_state: GamepadState,
    gamepad_status: String,
    pending_tick: bool,
}

fn default_gamepad_map() -> GamepadMap<Action> {
    GamepadMap::new()
        .bind_dpad(Action::Up, Action::Down, Action::Left, Action::Right)
        .bind_left_stick(Action::Up, Action::Down, Action::Left, Action::Right)
        .bind_button(GamepadButton::Start, Action::Pause)
        .bind_button(GamepadButton::East, Action::Restart)
        .bind_button(GamepadButton::Select, Action::ToggleReplay)
}

fn schedule_tick(ctx: &mut Context<AtlasHarbor>) -> Update {
    let running = ctx.state.sim.phase == Phase::Active || ctx.state.replay.is_some();
    if !running || ctx.state.pending_tick {
        return Update::render();
    }
    let delay = ctx.state.sim.clock.until_next();
    ctx.state.pending_tick = true;
    Update::render_with_command(ctx.link().command_after(delay, |link| link.send(Msg::Tick)))
}

impl AtlasHarbor {
    fn save_recording_if_configured(&self, state: &State) {
        let Some(path) = &self.record_out else {
            return;
        };
        let total = state.sim.tick.max(state.recorder.last_tick().unwrap_or(0));
        if let Ok(rec) = state.recorder.snapshot(total)
            && let Ok(text) = rec.encode(|a| a.encode())
        {
            let _ = fs::write(path, text);
        }
    }

    fn adopt_replay_prefix(state: &mut State, replay: &InputReplay<Action>) {
        let mut recorder = InputRecorder::with_seed(replay.recording().seed());
        for entry in &replay.recording().entries()[..replay.cursor()] {
            let _ = recorder.record(entry.tick, entry.input);
        }
        state.recorder = recorder;
    }

    fn advance_sim(&self, state: &mut State, now: Duration) {
        let delta = now.saturating_sub(state.sim.last);
        state.sim.last = now;

        if state.replay.is_some() {
            let steps = u64::from(state.sim.clock.advance(delta));
            for _ in 0..steps {
                let Some(replay) = state.replay.as_mut() else {
                    break;
                };
                if replay.is_finished(state.sim.tick) {
                    if let Some(done) = state.replay.take() {
                        Self::adopt_replay_prefix(state, &done);
                    }
                    break;
                }
                state.sim.tick += 1;
                let due: Vec<Action> = replay
                    .take_due(state.sim.tick)
                    .iter()
                    .map(|e| e.input)
                    .collect();
                for action in due {
                    state.sim.apply(&self.assets, action);
                }
                if replay.is_finished(state.sim.tick) {
                    if let Some(done) = state.replay.take() {
                        Self::adopt_replay_prefix(state, &done);
                    }
                    break;
                }
            }
        } else if state.sim.phase == Phase::Active {
            state.sim.tick += u64::from(state.sim.clock.advance(delta));
        }
    }

    fn start_replay(&self, state: &mut State, recording: InputRecording<Action>, now: Duration) {
        state.sim = Simulation::new(&self.assets);
        state.sim.last = now;
        let mut replay = recording.replay();
        let due: Vec<Action> = replay.take_due(0).iter().map(|e| e.input).collect();
        for action in due {
            state.sim.apply(&self.assets, action);
        }
        if !replay.is_finished(0) {
            state.replay = Some(replay);
        } else {
            Self::adopt_replay_prefix(state, &replay);
            state.replay = None;
        }
    }

    fn handle_action(&self, state: &mut State, action: Action, now: Duration) {
        self.advance_sim(state, now);
        match action {
            Action::Restart => {
                state.sim = Simulation::new(&self.assets);
                state.sim.last = now;
                state.recorder.clear();
                state.replay = None;
                state.gamepad_map.reset();
            }
            Action::ToggleReplay => {
                if let Some(active) = state.replay.take() {
                    Self::adopt_replay_prefix(state, &active);
                } else {
                    let candidate = if !state.recorder.is_empty() {
                        let total = state.sim.tick.max(state.recorder.last_tick().unwrap_or(0));
                        state.recorder.snapshot(total).ok()
                    } else {
                        state.last_recording.clone()
                    };
                    if let Some(recording) = candidate {
                        state.last_recording = Some(recording.clone());
                        self.start_replay(state, recording, now);
                    }
                }
            }
            other if other.is_recordable() => {
                if state.replay.is_some() {
                    return;
                }
                let _ = state.recorder.record(state.sim.tick, other);
                state.sim.apply(&self.assets, other);
            }
            _ => {}
        }
    }
}

impl Component for AtlasHarbor {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State {
            sim: Simulation::new(&self.assets),
            recorder: InputRecorder::new(),
            last_recording: self.initial_replay.clone(),
            replay: None,
            gamepad_map: default_gamepad_map(),
            gamepad_state: GamepadState::new(),
            gamepad_status: if self.gamepad_path.is_some() {
                "pad: connecting".to_owned()
            } else {
                "pad: keyboard".to_owned()
            },
            pending_tick: false,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let mut commands = Vec::new();

        if let Some(recording) = self.initial_replay.clone() {
            let now = ctx.elapsed();
            self.start_replay(&mut ctx.state, recording, now);
            if ctx.state.replay.is_some() && !ctx.state.pending_tick {
                let delay = ctx.state.sim.clock.until_next();
                ctx.state.pending_tick = true;
                commands.push(ctx.link().command_after(delay, |link| link.send(Msg::Tick)));
            }
        }

        if let Some(path) = self.gamepad_path.clone() {
            let cmd = ctx.link().command(move |link| {
                let mut file = match File::open(&path) {
                    Ok(file) => file,
                    Err(err) => {
                        link.send(Msg::GamepadError(err.to_string()));
                        return;
                    }
                };
                let id = GamepadId(0);
                let mapping = LinuxJsMapping::standard();
                link.send(Msg::Gamepad(GamepadEvent::Connected { id }));
                let mut buf = [0u8; LINUX_JS_EVENT_SIZE];
                while !link.is_cancelled() {
                    if file.read_exact(&mut buf).is_err() {
                        break;
                    }
                    for event in mapping.decode(id, buf, true) {
                        link.send(Msg::Gamepad(event));
                    }
                }
                link.send(Msg::Gamepad(GamepadEvent::Disconnected { id }));
            });
            commands.push(cmd);
        }

        let mut update = Update::none();
        for cmd in commands {
            update = update.merge(Update::render_with_command(cmd));
        }
        update
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Tick => {
                ctx.state.pending_tick = false;
                let now = ctx.elapsed();
                self.advance_sim(&mut ctx.state, now);
                schedule_tick(ctx)
            }
            Msg::Gamepad(event) => {
                ctx.state.gamepad_state.apply(event);
                ctx.state.gamepad_status = if ctx.state.gamepad_state.is_connected() {
                    format!("pad#{}", event.id().0)
                } else {
                    "pad: disconnected".to_owned()
                };
                if let Some(action) = ctx.state.gamepad_map.map_event(event) {
                    let now = ctx.elapsed();
                    self.handle_action(&mut ctx.state, action, now);
                }
                schedule_tick(ctx)
            }
            Msg::GamepadError(err) => {
                ctx.state.gamepad_status = format!("pad err: {err}");
                Update::render()
            }
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if !key.mods.is_empty() || !key.is_dispatched() {
            return KeyUpdate::unhandled(Update::none());
        }
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
            self.save_recording_if_configured(&ctx.state);
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        let pressed = key.kind == KeyEventKind::Press;
        let action = match key.code {
            KeyCode::Up | KeyCode::Char('w') => Action::Up,
            KeyCode::Down | KeyCode::Char('s') => Action::Down,
            KeyCode::Left | KeyCode::Char('a') => Action::Left,
            KeyCode::Right | KeyCode::Char('d') => Action::Right,
            KeyCode::Char('p' | ' ') if pressed => Action::Pause,
            KeyCode::Char('r') if pressed => Action::Restart,
            KeyCode::Char('v') if pressed => Action::ToggleReplay,
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        let now = ctx.elapsed();
        self.handle_action(&mut ctx.state, action, now);
        KeyUpdate::handled(schedule_tick(ctx))
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let sim = &state.sim;
        let map_bounds = self.assets.map.bounds();
        let camera = Camera::new(map_bounds.width, map_bounds.height);
        let mut scene = Scene::new(camera);
        scene.tiles(&self.assets.map, |p, tile| Some(tile.paint(p, sim.tick)));

        if sim.phase == Phase::Docked {
            scene.sprite(
                &self.assets.dock_lit,
                Point::new(self.assets.dock.x - 2, self.assets.dock.y - 1),
            );
        } else {
            let elapsed = STEP * (sim.tick as u32);
            scene.sprite(
                &self.assets.dock_sprite,
                Point::new(self.assets.dock.x - 2, self.assets.dock.y - 1),
            );
            for &beacon in &sim.beacons {
                scene.clip(
                    &self.assets.beacon_clip,
                    elapsed,
                    Point::new(beacon.x - 2, beacon.y - 1),
                );
            }
            scene.sprite(
                &self.assets.craft,
                Point::new(sim.boat.x - 1, sim.boat.y - 1),
            );
        }

        let collected = self.assets.beacons.len() - sim.beacons.len();
        let mode_badge = if let Some(replay) = &state.replay {
            format!("REPLAY {}/{}", sim.tick, replay.recording().total_ticks())
        } else {
            format!("REC {}t", sim.tick)
        };
        let header = Text::from_spans([
            Span::new(" ATLAS HARBOR ").fg(INK).bg(MINT).bold(),
            Span::new(format!(
                "  BEACONS {collected}/{}  ",
                self.assets.beacons.len()
            ))
            .fg(GOLD)
            .bold(),
            Span::new(mode_badge).fg(CORAL).bold(),
        ])
        .style(Style::new().bg(INK));

        let status_text = match sim.phase {
            Phase::Docked => "Docked! Press V to replay or R to reset",
            Phase::Paused => "Paused (P to resume)",
            _ if sim.blocked => "Blocked by reef or breakwater",
            _ if sim.beacons.is_empty() => "All beacons lit — head to the dock",
            _ => "Collect all 3 beacons (*) then dock",
        };
        let status = Element::from(
            Text::from_spans([
                Span::new(format!(" {status_text}  ")).fg(FOAM).bold(),
                Span::new(format!("[{}]", state.gamepad_status)).fg(MINT),
            ])
            .style(Style::new().bg(PANEL)),
        )
        .semantic_role(SemanticRole::Status)
        .semantic_live(SemanticLive::Polite)
        .semantic_name(format!(
            "{status_text}. {collected} of {} beacons.",
            self.assets.beacons.len()
        ));

        let board = Element::from(scene.into_canvas())
            .automation_id("harbor-chart")
            .semantic_role(SemanticRole::Image)
            .semantic_name(format!(
                "Craft at {}, {}. {} beacons remaining.",
                sim.boat.x,
                sim.boat.y,
                sim.beacons.len()
            ));

        let controls = Text::from_spans([
            Span::new(" Arrows/WASD ").fg(MINT).bold(),
            Span::new("sail  ").fg(FOAM),
            Span::new(" V ").fg(MINT).bold(),
            Span::new("replay  ").fg(FOAM),
            Span::new(" R ").fg(MINT).bold(),
            Span::new("reset  ").fg(FOAM),
            Span::new(" Q ").fg(MINT).bold(),
            Span::new("quit").fg(FOAM),
        ]);

        Center::new()
            .style(Style::new().bg(INK))
            .child(
                VStack::new()
                    .gap(0)
                    .child(header)
                    .child(board)
                    .child(status)
                    .child(controls),
            )
            .into()
    }
}

fn parse_args() -> AtlasHarbor {
    let mut app = AtlasHarbor::new();
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--gamepad" => {
                app.gamepad_path = args.next().map(PathBuf::from);
            }
            "--record" => {
                app.record_out = args.next().map(PathBuf::from);
            }
            "--replay" => {
                if let Some(path) = args.next()
                    && let Ok(text) = fs::read_to_string(path)
                    && let Ok(rec) = InputRecording::decode(&text, Action::decode)
                {
                    app.initial_replay = Some(rec);
                }
            }
            _ => {}
        }
    }
    app
}

fn main() -> Result<()> {
    App::new().mount(parse_args()).run()
}

#[cfg(test)]
mod tests {
    use tui_lipan::TestBackend;

    use super::*;

    fn viewport() -> Rect {
        Rect {
            w: 60,
            h: 20,
            ..Rect::default()
        }
    }

    fn press(backend: &mut TestBackend<AtlasHarbor>, ch: char) {
        backend
            .send_key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE))
            .unwrap();
    }

    fn js_packet(value: i16, kind: u8, number: u8) -> [u8; LINUX_JS_EVENT_SIZE] {
        let [lo, hi] = value.to_le_bytes();
        [0, 0, 0, 0, lo, hi, kind, number]
    }

    #[test]
    fn tiled_map_atlas_and_deterministic_tick_replay_match_frame_for_frame() {
        let mut live = TestBackend::new_with_viewport(AtlasHarbor::new(), viewport());
        live.render();

        let route = [
            ('d', 5),
            ('w', 3), // north beacon (8, 2)
            ('s', 7),
            ('d', 5), // south beacon (13, 9)
            ('d', 9),
            ('w', 4), // east beacon (22, 5)
            ('d', 2),
            ('w', 3), // dock (24, 2)
        ];
        for (ch, count) in route {
            for _ in 0..count {
                press(&mut live, ch);
                live.advance(STEP);
                live.pump().unwrap();
            }
        }

        assert_eq!(live.state().sim.phase, Phase::Docked);
        assert!(live.state().sim.beacons.is_empty());
        let expected_tick = live.state().sim.tick;
        let expected_frame = live.capture_frame();
        assert!(expected_frame.plain_text().contains("*[#]*"));

        // Serialize and decode the recorded run, then replay in a fresh backend.
        let recording = live.state().recorder.snapshot(expected_tick).unwrap();
        let encoded = recording.encode(|a| a.encode()).unwrap();
        let decoded = InputRecording::decode(&encoded, Action::decode).unwrap();

        let mut replay_app = AtlasHarbor::new();
        replay_app.initial_replay = Some(decoded);
        let mut replay = TestBackend::new_with_viewport(replay_app, viewport());
        replay.render();
        for _ in 0..expected_tick {
            replay.advance(STEP);
            replay.pump().unwrap();
        }

        assert_eq!(replay.state().sim.phase, Phase::Docked);
        assert_eq!(replay.state().sim.boat, live.state().sim.boat);
        assert_eq!(replay.state().sim.tick, expected_tick);
        assert!(replay.state().replay.is_none());
        assert_eq!(replay.capture_frame(), expected_frame);
    }

    #[test]
    fn linux_js_gamepad_packets_steer_with_hysteresis_and_clean_disconnect() {
        let mut backend = TestBackend::new_with_viewport(AtlasHarbor::new(), viewport());
        backend.render();
        let start = backend.state().sim.boat;
        let mapping = LinuxJsMapping::standard();
        let pad = GamepadId(0);

        backend
            .dispatch(Msg::Gamepad(GamepadEvent::Connected { id: pad }))
            .unwrap();

        // Analog stick crosses threshold -> moves right once; wobble stays latched.
        for packet in [
            js_packet(20_000, 0x02, 0),
            js_packet(12_000, 0x02, 0),
            js_packet(24_000, 0x02, 0),
        ] {
            for ev in mapping.decode(pad, packet, true) {
                backend.dispatch(Msg::Gamepad(ev)).unwrap();
            }
        }
        assert_eq!(backend.state().sim.boat, Point::new(start.x + 1, start.y));

        // D-pad vertical hat axis pushes Up (-32767) on axis 7.
        for ev in mapping.decode(pad, js_packet(-32_767, 0x02, 7), true) {
            backend.dispatch(Msg::Gamepad(ev)).unwrap();
        }
        assert_eq!(
            backend.state().sim.boat,
            Point::new(start.x + 1, start.y - 1)
        );
        assert!(backend.capture_frame().plain_text().contains("[pad#0]"));

        // Disconnect clears stick state and updates status.
        backend
            .dispatch(Msg::Gamepad(GamepadEvent::Disconnected { id: pad }))
            .unwrap();
        assert!(
            backend
                .capture_frame()
                .plain_text()
                .contains("[pad: disconnected]")
        );
    }

    #[test]
    fn in_app_replay_toggle_and_semantic_status_report_harbor_state() {
        use tui_lipan::automation::{AutomationOptions, AutomationSession, AutomationStep};

        let mut backend = TestBackend::new_with_viewport(AtlasHarbor::new(), viewport());
        backend.render();
        press(&mut backend, 'd');
        backend.advance(STEP);
        backend.pump().unwrap();
        press(&mut backend, 'w');
        backend.advance(STEP);
        backend.pump().unwrap();
        let live_boat = backend.state().sim.boat;

        // Press 'v' to trigger deterministic in-app replay from tick 0.
        press(&mut backend, 'v');
        assert!(backend.state().replay.is_some());
        assert!(backend.capture_frame().plain_text().contains("REPLAY"));
        for _ in 0..2 {
            backend.advance(STEP);
            backend.pump().unwrap();
        }
        assert!(backend.state().replay.is_none());
        assert_eq!(backend.state().sim.boat, live_boat);

        let mut session =
            AutomationSession::new(AtlasHarbor::new(), AutomationOptions::default()).unwrap();
        session
            .execute_all([AutomationStep::key(KeyEvent::new(
                KeyCode::Left,
                KeyMods::NONE,
            ))])
            .unwrap();
        let tree = &session.snapshot().semantics;
        assert!(tree.nodes().any(|n| {
            n.role == SemanticRole::Image
                && n.name
                    .as_deref()
                    .is_some_and(|s| s.contains("Craft at 2, 5"))
        }));
        assert!(tree.nodes().any(|n| {
            n.role == SemanticRole::Status
                && n.live == SemanticLive::Polite
                && n.name
                    .as_deref()
                    .is_some_and(|s| s.contains("0 of 3 beacons"))
        }));
    }

    #[test]
    fn canceling_replay_mid_run_adopts_prefix_and_records_manual_takeover() {
        let mut backend = TestBackend::new_with_viewport(AtlasHarbor::new(), viewport());
        backend.render();

        // Initial 5-tick run sailing east.
        for _ in 0..5 {
            press(&mut backend, 'd');
            backend.advance(STEP);
            backend.pump().unwrap();
        }
        assert_eq!(backend.state().sim.tick, 5);

        // Start replay, let 1 tick play (ticks 0 and 1 move east twice), then cancel with 'v'.
        press(&mut backend, 'v');
        backend.advance(STEP);
        backend.pump().unwrap();
        assert_eq!(backend.state().sim.tick, 1);
        press(&mut backend, 'v');
        assert!(backend.state().replay.is_none());

        // Steer north during ticks 1..4; every input must be recorded without dropping.
        for _ in 0..3 {
            press(&mut backend, 'w');
            backend.advance(STEP);
            backend.pump().unwrap();
        }
        let takeover_boat = backend.state().sim.boat;
        let takeover_tick = backend.state().sim.tick;
        assert_eq!(takeover_tick, 4);
        assert_eq!(backend.state().recorder.len(), 5); // 2 replayed east + 3 manual north

        // Replaying the newly spliced timeline reproduces the exact takeover position.
        press(&mut backend, 'v');
        for _ in 0..takeover_tick {
            backend.advance(STEP);
            backend.pump().unwrap();
        }
        assert!(backend.state().replay.is_none());
        assert_eq!(backend.state().sim.boat, takeover_boat);
        assert_eq!(backend.state().sim.tick, takeover_tick);
    }
}
