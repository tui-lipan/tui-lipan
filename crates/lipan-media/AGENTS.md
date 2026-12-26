# lipan-media

- Keep [frames and views](src/lib.rs) usable on wasm. Native images use the
  alt label in text captures. Web and `.cells(true)` use half blocks. Check
  both paths in the [view tests](tests/view.rs).
- Keep [playback](src/native/mod.rs) native and audio opt-in. Use trusted,
  finite local files. FFmpeg's file protocol still lets playlists read other
  local files. Stop and drop must reap child processes.
- On seek, discard queued frames and reposition every audible track.
  A paused seek still needs ticks until its preview arrives. Follow
  `needs_tick()` in the [player example](examples/player.rs) and keep at
  most one UI update outstanding. See [Drive a player](README.md#drive-a-player).
- A [repeated region](README.md#repeat-a-region) jumps on the running clock.
  Keep a buffered mix and the waiting decoder across the jump, and drop both on
  pause, seek and stop. Never show a picture from the region's end onward.

Run `cargo test -p lipan-media`. For decoder or mixer changes, also run
`cargo test -p lipan-media --lib -- --ignored` with FFmpeg and ffprobe.
These tests generate fixtures and leave the audio device closed. For view
or dependency changes, run the [wasm check](README.md#headless-checks).
