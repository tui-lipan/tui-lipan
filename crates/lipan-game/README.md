# lipan-game

An optional companion for making cell-based games with
[tui-lipan](https://github.com/tui-lipan/tui-lipan). It depends on the
framework with default features disabled. Adding it to an app leaves the
choice of framework features with the app.

## Play Night Ferry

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

## Advance time

Keep `FixedStep` and your last `ctx.elapsed()` reading in component state.
In the update handler, pass the time **difference** to `advance` and run the
returned number of fixed updates. Excess whole steps beyond the catch-up
limit are dropped to bound work after a stall. The fractional remainder
survives. Schedule one wakeup with `ctx.link().command_after(clock.until_next(), ...)`.
Stop scheduling while paused and refresh your time reading on resume.

See `examples/night_ferry/main.rs` for the timer and keyboard loop and
`examples/night_ferry/chart.rs` for the responsive chart. A browser app
should enable tui-lipan's `web` feature for session timers.

Run `cargo test -p lipan-game` for the library, keyboard playthrough,
hosted cell output, accessibility and documentation tests.
