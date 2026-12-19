# Engine boundaries

The behavior and performance reference is [tui-lipan 9ebf3c3](https://github.com/tui-lipan/tui-lipan/tree/9ebf3c3d336835adc4c13b026de904a9fc45effe/crates/lipan-vt).
With Rust 1.96.1 on Linux the standalone all-feature suite passed 60 tests and one
doctest. Reproduce in that checkout with `cargo test -p lipan-vt --all-features`.
The original four-engine runner is in `benches/standalone-vt` at that revision.

* Applications own a single-threaded `Terminal`. Feed arbitrary byte fragments,
  consume replies in order, and borrow rows until the next mutation. Hosts own
  I/O, rendering, input, clipboard policy, sync deadlines and image decoding.
* Framework integrations need the grid, damage, ordered observer callbacks,
  cursor anchors and replay. A foreign grid adapter owns any representation
  conversions. Borrow cells in place and keep all platform dependencies there.
* Parsing and grid editing share one ordered dispatch stream. The fast paths
  must preserve cursor and reply ordering, grapheme continuation across reads,
  and synchronized frame boundaries. A semantic scanner also serves hosts
  driving a separate grid. Keep parser internals private.
* The reference delegates streaming syntax and DEC graphics to vte 0.15 and
  optionally exposes Alacritty 0.26 cells. Both are migration targets. Keep
  memchr for scans, smallvec and rustc-hash for compact storage and lookup,
  unicode-width and unicode-segmentation for display semantics, base64 for
  payloads and optional serde for host state.

## Qualification

Compare identical fragment schedules and inspect final cells, cursor, history,
damage and replies. The [historical reports](https://github.com/tui-lipan/tui-lipan/tree/9ebf3c3d336835adc4c13b026de904a9fc45effe/docs/terminal)
distinguish live output from restore fidelity, visible markers from complete
scrollback, and engine throughput from loaded PTY latency. Keep these endpoints
separate. Record compiler, machine, rotations and exclusions with measurements.
