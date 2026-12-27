# lipan-game

An optional companion for making cell-based games with
[tui-lipan](https://github.com/tui-lipan/tui-lipan). It depends on the
framework with default features disabled. Adding it to an app leaves the
choice of framework features with the app.

## Play Night Ferry and Atlas Harbor

![Night Ferry with a boat, islands and navigation lights](https://raw.githubusercontent.com/tui-lipan/tui-lipan/main/assets/showcase/night-ferry.png)

From the root of a framework checkout, run `cargo run -p lipan-game --example night_ferry`.
Use a terminal at least 32 columns wide and 10 rows tall. The chart scrolls
with your boat. Collect three floating lights (`*`), then reach the striped
tower before fog covers the bay. The 90-second clock starts on your first move.

| Key | Action |
| --- | --- |
| Arrows or WASD | Sail two columns or one row. Cross the shallows and steer around sand and trees. |
| M | Switch between timed play and calm mode. Calm freezes the clock and decorative motion. |
| Space or P | Pause or resume. After losing focus or shrinking below the minimum size, resume manually. |
| R | Restart in the current mode. |
| Q or Esc | Quit. |

The bearing counts moves toward the nearest light, then toward port.
For example, `9E 3N` means nine moves east and three north in open water.
You may need to steer around an island first. The live status reports
blocked movement, pickups and the next bearing. The chart has an accessible
name with the boat's position and remaining light count.

To try Tiled JSON map import, sprite atlas slicing, live tick-indexed replay
and optional Linux gamepad input together, run:

```bash
cargo run -p lipan-game --example atlas_harbor
# Optional flags: --gamepad /dev/input/js0  --record run.replay  --replay run.replay
```

## Draw a scene

Run `cargo add tui-lipan lipan-game`. The two share a version, so keep them on
the same release series. The library exports its types at the crate root.
Positions count cells from the top left. Positive x points right and
positive y points down.

```rust
use lipan_game::{Camera, Point, Scene, Sprite, TileMap};
use tui_lipan::{AsciiCell, Element};

let map = TileMap::from_fn(30, 12, |p| if p.x == 14 { '#' } else { '.' });
let ship = Sprite::from_rows(&[" > ", "==="], |ch| {
    (ch != ' ').then(|| AsciiCell::new(ch))
}).unwrap();
let start = ship.bounds(Point::new(4, 5));
let end = map.slide(start, Point::new(20, 0), |tile| *tile == '#');
assert_eq!(end.origin.x, 11);

let camera = Camera::new(16, 8).follow(end.origin, map.bounds());
let mut scene = Scene::new(camera);
scene.tiles(&map, |_, tile| Some(AsciiCell::new(*tile)))
     .sprite(&ship, end.origin);
let board = Element::from(scene.into_canvas()).semantic_name("Ship beside a wall");
```

- Store terrain in a dense `TileMap<T>` and edit individual tiles with
  `get_mut`. Allocate the `Scene` for the viewport. Only visible cells are
  painted, in call order. `Camera::unproject` converts local hits to world positions.
- Supply single-column glyphs. A palette can return a styled `AsciiCell`,
  a space to clear a glyph, or `None` to preserve the entire cell. Missing
  backgrounds inherit the previous layer. Import existing animation frames
  with `Sprite::from_buffer(&frame.buffer, Some(' '))`.
- Group timed sprites into a reusable `SpriteClip` with `Playback::Loop` or
  `Playback::Once` (using `SpriteClip::new` for variable frame durations or
  `SpriteClip::uniform` for equal intervals). Clips hold no wall clock: pass
  simulation elapsed time to `frame`, `frame_index`, `is_finished`, `until_next`
  or `Scene::clip`, which stamps through the same viewport clipping and
  transparency rules as `Scene::sprite`.

```rust
use std::time::Duration;
use lipan_game::{Camera, Playback, Point, Scene, Sprite, SpriteClip};
use tui_lipan::AsciiCell;

let bright = Sprite::from_rows(&["*"], |ch| Some(AsciiCell::new(ch))).unwrap();
let dim = Sprite::from_rows(&["."], |ch| Some(AsciiCell::new(ch))).unwrap();
let beacon = SpriteClip::new(
    [(bright, Duration::from_millis(200)), (dim, Duration::from_millis(600))],
    Playback::Loop,
)
.unwrap();

assert_eq!(beacon.frame_index(Duration::from_millis(250)), 1);
assert_eq!(beacon.until_next(Duration::from_millis(250)), Some(Duration::from_millis(550)));

let mut scene = Scene::new(Camera::new(4, 2));
scene.clip(&beacon, Duration::from_millis(800), Point::new(1, 1));
```

- Use `Bounds::intersects` for rectangular pickups and `TileMap::blocked`
  for terrain checks. Right and bottom edges are exclusive. `slide` sweeps
  each axis in turn, horizontal first. The map boundary is solid. Sprite
  bounds include transparent cells, so supply a smaller hitbox if needed.
- Return the canvas as a widget in your component. The same cells reach
  terminal, web, hosted rendering and text captures. Give the board a
  semantic name and put progress in a separate text status.

## Import tilemaps and slice sprite atlases

Import maps without external parsers using three formats:

- `TileMap::from_text` parses rectangular character maps (handling `\n` and `\r\n`)
  and passes each `(Point, char)` to your mapper so you can collect spawns or markers
  in one pass.
- `TileMap::from_csv` parses numeric tile ID grids, including Tiled CSV exports with
  trailing commas.
- `TiledMap::from_json` parses uncompressed Tiled JSON maps (`.tmj` / `.json`),
  exposing `tilelayer` grids with `TiledGid` flip-bit decoding and `objectgroup`
  layers converted to cell `Point` or `Bounds`.

```rust
use lipan_game::{Point, TileMap, TiledMap};

let csv = TileMap::from_csv("1, 1,\n1, 0\n", |_, id| Some(id)).unwrap();
assert_eq!(csv.get(Point::new(1, 1)), Some(&0));

let json = r#"{
  "width": 2, "height": 1, "tilewidth": 16, "tileheight": 16,
  "layers": [
    { "name": "ground", "type": "tilelayer", "data": [1, 2147483650] },
    { "name": "objs", "type": "objectgroup", "objects": [
      { "id": 1, "name": "spawn", "class": "player", "x": 16, "y": 0 }
    ]}
  ]
}"#;
let map = TiledMap::from_json(json).unwrap();
let gid = *map.tile_layer("ground").unwrap().tiles().get(Point::new(1, 0)).unwrap();
assert_eq!(gid.id(), 2);
assert!(gid.flip_h());
let spawn = map.object_layer("objs").unwrap().find("spawn").unwrap();
assert_eq!(map.object_cell(spawn), Point::new(1, 0));
```

Use `SpriteAtlas` and `AtlasGrid` to slice character-art sheets or `AsciiCanvasBuffer`
sheets into individual `Sprite` stamps, named regions, or timed `SpriteClip` animations
while preserving transparent holes:

```rust
use std::time::Duration;
use lipan_game::{AtlasGrid, Bounds, Playback, Point, SpriteAtlas};
use tui_lipan::AsciiCell;

let sheet = "A.|B.\n..|..\n";
let mut atlas = SpriteAtlas::from_text(sheet, |ch| {
    (ch != '.').then(|| AsciiCell::new(ch))
}).unwrap();
let grid = AtlasGrid::new(2, 2).unwrap().spacing(1, 0);
let clip = atlas.uniform_clip_from_grid(
    grid,
    [(0, 0), (1, 0)],
    Duration::from_millis(100),
    Playback::Loop,
).unwrap();
assert_eq!(clip.frame_count(), 2);
assert!(atlas.define("first", Bounds::new(Point::new(0, 0), 2, 2)));
assert!(atlas.sprite("first").is_some());
```

## Record and replay inputs by tick

Keep recording and replay strictly deterministic on simulation ticks with no wall
clock. Record gameplay actions with `InputRecorder`, freeze them into an
`InputRecording`, optionally serialize to the human-readable `lipan-replay v1`
text format with `encode` / `decode`, and consume due entries each tick through
`InputReplay::take_due`:

```rust
use lipan_game::{InputRecorder, InputRecording};

let mut rec = InputRecorder::with_seed(7);
rec.record(0, "right").unwrap();
rec.record(2, "up").unwrap();
let recording = rec.finish(3).unwrap();

let text = recording.encode(|s| (*s).to_owned()).unwrap();
let decoded = InputRecording::decode(&text, |s| Some(s.to_owned())).unwrap();
let mut player = decoded.replay();

assert_eq!(player.take_due(0).len(), 1);
assert!(player.take_due(1).is_empty());
assert_eq!(player.take_due(2)[0].input, "up");
assert!(player.is_finished(3));
```

## Gamepad support

`GamepadEvent` uses exact `i16` axis values and W3C Standard Gamepad button names
so gamepad input is portable, `Eq + Hash`, and directly recordable by tick.
Map events explicitly to your game's actions with `GamepadMap` (which applies
analog deadzone hysteresis and clears state on disconnect):

- **Web / snapshot hosts**: convert browser `navigator.getGamepads()` arrays with
  `StandardGamepadSnapshot::from_w3c` and diff frames with `GamepadPoller`.
- **Linux `/dev/input/js*` hosts**: read 8-byte packets on a background `Command`
  and decode them with `LinuxJsMapping::standard()` (see `examples/atlas_harbor/main.rs`).

```rust
use lipan_game::{
    GamepadButton, GamepadId, GamepadMap, GamepadPoller, StandardGamepadSnapshot,
};

let mut poller = GamepadPoller::new();
let mut map = GamepadMap::new()
    .bind_dpad("up", "down", "left", "right")
    .bind_left_stick("up", "down", "left", "right")
    .bind_button(GamepadButton::Start, "pause");

let mut buttons = [false; 17];
buttons[9] = true; // W3C Start
let snap = StandardGamepadSnapshot::from_w3c(&buttons, &[0.9, 0.0, 0.0, 0.0]);
let actions: Vec<_> = poller
    .update(GamepadId(0), Some(snap))
    .into_iter()
    .filter_map(|ev| map.map_event(ev))
    .collect();
assert_eq!(actions, vec!["pause", "right"]);
```

## Advance time

Keep `FixedStep` and your last `ctx.elapsed()` reading in component state.
In the update handler, pass the time **difference** to `advance` and run the
returned number of fixed updates. Excess whole steps beyond the catch-up
limit are dropped to bound work after a stall. The fractional remainder
survives. Schedule one wakeup with `ctx.link().command_after(clock.until_next(), ...)`.
Stop scheduling while paused and refresh your time reading on resume.

See `examples/night_ferry/main.rs` for the timer and keyboard loop,
`examples/night_ferry/chart.rs` for the responsive chart, and
`examples/atlas_harbor/main.rs` for Tiled import, sprite atlas slicing,
tick replay and live Linux gamepad integration. A browser app should enable
tui-lipan's `web` feature for session timers.

Run `cargo test -p lipan-game` for the library, examples, keyboard and replay
playthroughs, hosted cell output, accessibility and documentation tests.
