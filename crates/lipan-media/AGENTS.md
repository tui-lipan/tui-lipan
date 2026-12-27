# lipan-media

- Keep [frames, waveforms and timeline views](src/lib.rs) usable on wasm.
  Native images use the alt label in text captures. Web and `.cells(true)` use
  half blocks. Check video, waveform and interactive timeline paths in the
  [view tests](tests/view.rs).
- Keep [playback](src/native/mod.rs) native and audio opt-in (muted startup).
  Use trusted, finite local files. FFmpeg's file protocol still lets playlists
  read other local files. Stop and drop must reap child processes, including
  `ffplay` and its stderr clock reader.
- On seek, discard queued frames and reposition every audible track.
  A paused seek still needs ticks until its preview arrives. Follow
  `needs_tick()` in the [player example](examples/player.rs) and keep at
  most one UI update outstanding. See [Drive a player](README.md#drive-a-player).
- Adjustable playback speed (`0.25..=4.0`) scales media clock steps, video
  decode rate (capped at 24 wall fps), region preroll and chained `atempo`
  filters (omitted at `1.0×`). Keep `AudioClock` monotonic and falling back
  to wall time when no sink playhead arrives.
- A [repeated region](README.md#repeat-a-region) jumps on the running clock.
  Keep a buffered mix and the waiting decoder across the jump, and drop both on
  pause, seek, speed change and stop. Never show a picture from the region's
  end onward.

Run `cargo test -p lipan-media`. For decoder, mixer, waveform or dummy-audio
sync changes, also run `cargo test -p lipan-media --lib -- --ignored` with
FFmpeg, ffprobe and ffplay (tests use `SDL_AUDIODRIVER=dummy` and leave the
real audio device closed). For view or dependency changes, run the
[wasm check](README.md#headless-checks).
