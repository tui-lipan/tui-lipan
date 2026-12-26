# lipan-game

- Keep input bindings and timer scheduling in [Night Ferry](examples/night_ferry/main.rs).
  Pass elapsed deltas to [FixedStep](src/clock.rs). After a stall, discard
  excess whole steps but carry the fractional remainder. Reset the time
  baseline on resume. See [Advance time](README.md#advance-time).
- Keep simulation coordinates in world cells. Clip [drawing](src/scene.rs)
  to the viewport and use [`Camera::unproject`](src/geometry.rs) for local hits.
  A transparent cell preserves the layer below. A space clears its glyph.
- Keep [SpriteClip](src/clip.rs) pure and deterministic: seek frames by
  simulation elapsed `Duration` with no wall clock, and draw through
  `Scene::clip` / `Scene::sprite`.
- [Collision checks](src/map.rs) treat the map boundary as solid. Exclude
  the right and bottom edges of each rectangle. Sweep X before Y. Include
  transparent cells in sprite bounds. See [Draw a scene](README.md#draw-a-scene).

Run `cargo test -p lipan-game` for the library and example. For input or
rendering changes, `cargo test -p lipan-game --example night_ferry` isolates
the keyboard playthrough, hosted output and accessibility checks.
