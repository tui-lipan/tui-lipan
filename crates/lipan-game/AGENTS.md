# lipan-game

- Keep input bindings, host device readers and timer scheduling in examples
  ([Night Ferry](examples/night_ferry/main.rs), [Atlas Harbor](examples/atlas_harbor/main.rs)).
  Pass elapsed deltas to [FixedStep](src/clock.rs). After a stall, discard
  excess whole steps but carry the fractional remainder. Reset the time
  baseline on resume. See [Advance time](README.md#advance-time).
- Keep simulation coordinates in world cells. Clip [drawing](src/scene.rs)
  to the viewport and use [`Camera::unproject`](src/geometry.rs) for local hits.
  A transparent cell preserves the layer below. A space clears its glyph.
- Keep [SpriteClip](src/clip.rs) and [SpriteAtlas](src/atlas.rs) pure and
  deterministic: seek frames by simulation elapsed `Duration` with no wall
  clock, preserve transparent holes when slicing, and draw through
  `Scene::clip` / `Scene::sprite`.
- [Collision checks](src/map.rs) treat the map boundary as solid. Exclude
  the right and bottom edges of each rectangle. Sweep X before Y. Include
  transparent cells in sprite bounds. See [Draw a scene](README.md#draw-a-scene).
- Keep [tilemap import](src/tilemap.rs), [input replay](src/replay.rs) and
  [gamepad handling](src/gamepad.rs) deterministic and dependency-free with
  `#![forbid(unsafe_code)]`. Index recordings strictly by monotonic simulation
  tick, quantize gamepad axes to `i16` with explicit mapping and deadzone
  hysteresis, and never own timers or threads in the library crate.

Run `cargo test -p lipan-game` for the library, doctests and examples. Use
`cargo test -p lipan-game --example night_ferry` or
`cargo test -p lipan-game --example atlas_harbor` to isolate one example.
