# lipan-media

Display RGB frames in a tui-lipan app, or play a local video or audio file
with a synchronized set of soundtracks. The companion crate owns its public
API. Adding a normal dependency on `tui-lipan` alone leaves media disabled.

## Try it

Run from a [framework](https://github.com/tui-lipan/tui-lipan) checkout. The gradient example needs no external programs.

```sh
cargo run -p lipan-media --example frame
cargo run -p lipan-media --example player -- movie.mkv
cargo run -p lipan-media --example player -- movie.mkv commentary.wav
cargo run -p lipan-media --example player -- song.flac
```

For file playback install `ffprobe` and `ffmpeg` on PATH. Sound also needs
`ffplay` with an SDL audio device. Use trusted, finite local files that FFmpeg can
seek and probe. Inputs are passed as separate arguments with the file protocol
allowed. This does not sandbox FFmpeg or prevent a playlist from reading
other local files. Streams, URLs and live inputs are outside this API.

The player starts **muted**. Space pauses or resumes. Left and Right seek
five seconds, Home rewinds, L toggles repeat, M toggles sound at 30% volume,
C switches the picture to colored text, and Q or Escape exits. To repeat a part,
press A at its start and B at its end. X clears the region, Home returns to its
start, and comma and period pause and step by one picture. With a second
file the example gives the primary soundtrack 60% and the second 40%.

## Use in a component

```sh
cargo add tui-lipan lipan-media
```

`lipan-media` shares its version with tui-lipan. Keep both on the same release
series, since the views convert into that series' `Element`.

```rust
use lipan_media::{VideoFrame, VideoView};
use tui_lipan::Element;

fn picture(frame: Option<&VideoFrame>, cols: u16, rows: u16) -> Element {
    VideoView::new(frame)
        .size(cols, rows)
        .alt("Camera facing the stage")
        .into()
}
```

Construct a frame with `VideoFrame::from_rgb(width, height, bytes)` from
packed RGB24 with no padding. A clone shares the immutable picture. Native
builds prepare PNG bytes once per picture for the framework's `Image` and
host image scene. Web builds draw colored half blocks through `AsciiCanvas`.
Inline output and text captures of a native `Image` use the alt label.
Use `.cells(true)` to include the picture in text captures or request the
half-block projection on every host. It assumes
two square samples per cell, preserves aspect ratio and pads with black.
The label is visible when the frame is absent and names the image for
assistive technology. Give playback status and actions their own controls.

## Drive a player

```rust,no_run
use lipan_media::{AudioMix, MediaError, MediaPlayer, PlaybackState, VideoFrame};
use std::time::Duration;

fn play(mut present: impl FnMut(Option<VideoFrame>) -> bool) -> Result<(), MediaError> {
    let mut player = MediaPlayer::open("movie.mkv")?;
    let mix = AudioMix::new(60).track("commentary.wav", 40).volume(30);
    player.set_audio(Some(mix))?;
    player.play()?;
    while player.state() == PlaybackState::Playing {
        player.tick()?;
        if !present(player.frame().cloned()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}
```

Own the player in a background command. See [the player example](examples/player.rs)
for the control channel, cancellation and at most one outstanding UI update.
Call `tick()` about every 20–40 ms during playback and while awaiting a paused
preview. `needs_tick()` covers both states. The player reads a monotonic wall clock. Late ticks skip past due pictures
and carry elapsed time across loops. The UI can keep its own refresh rate.
`position()` returns the last sampled time.

- `open` probes the file and starts paused at zero. `play` resumes or restarts
  after the end. `pause` freezes the picture. `stop` clears it and rewinds.
- `seek(Duration)` clamps to the primary duration and preserves play or pause.
  It discards queued pictures, requests a fresh preview when paused, and seeks
  every audible track when playing. `set_looping(true)` restarts all tracks at
  the primary boundary.
- `set_loop_region(Some(start..end))` repeats part of the file. See
  [Repeat a region](#repeat-a-region).
- Audio is opt-in. `set_audio(None)` mutes. Set a new mix to change the levels
  while playing. Gains are linear percentages capped at 100. Their sum can
  clip, so leave headroom. `AudioMix::new(0)` omits the original soundtrack.
  The first audio stream of each additional file starts at time zero. Short
  tracks become silent and long tracks end with the primary file.
- `MediaError` reports probe, launch, I/O and playback failures. Drop and stop release all child processes. Pausing
  before a first picture lets it finish decoding on subsequent ticks. A failed tick pauses the player.
  Missing programs are reported when the operation first needs them.

Native playback samples the first non-cover video stream at 24 fps up to
640 × 360 pixels with a two-frame queue. FFmpeg mixes to 48 kHz stereo PCM.
Audio device buffering, decoder startup and process restarts can produce a
short offset or gap at a seek, mix change or loop. This is a preview player
without device-clock synchronization. On wasm supply frames from the host
and handle transport and audio there.

## Repeat a region

```rust,no_run
# use lipan_media::{MediaError, MediaPlayer};
# use std::time::Duration;
# fn preview(player: &mut MediaPlayer) -> Result<(), MediaError> {
let region = Duration::from_millis(12_340)..Duration::from_millis(15_200);
player.set_loop_region(Some(region))?;
player.play()
# }
```

Reaching the end jumps to the start, with or without `set_looping`. If the
position is outside the region it moves to the start right away. A paused
player then shows that picture, also right after `open` or `stop`. Keep ticking
while `needs_tick()` is true. You can still seek anywhere. Playing from before
the region leads into it, and playing from its end or later continues to the
end of the file. `None` clears the region and playback carries on.

- Both ends are clamped to the file. The start is kept exactly, and the length is
  rounded down to a millisecond. A shortfall below a microsecond is forgiven,
  so six steps of `Duration::from_secs(1) / 24` make 250 ms. `loop_region()`
  returns the result. Less than 250 ms gives `MediaError::InvalidRegion` and
  keeps the previous region.
- The end is exclusive. No picture or sound from the end onward is used. The
  picture changes on the first tick after a boundary, on the 24 fps grid
  that starts at the region. Late ticks don't add up over repeated passes.
- In regions up to one minute, all soundtracks repeat sample for sample
  without a gap in one FFmpeg process, using up to about 23 MB. Longer regions
  and a lead-in restart the mix at the boundary, with the short gap described
  above. The wall clock and the audio device can drift slowly in a long
  session. A seek or pause and play aligns them again.
- A second video decoder waits at the start during the last second of each
  pass, so the first picture is normally ready at the jump. On a slow machine or
  with short regions the placeholder can show briefly.

## Headless checks

```sh
cargo test -p lipan-media
cargo test -p lipan-media --lib -- --ignored
cargo check -p lipan-media --lib --target wasm32-unknown-unknown --features tui-lipan/web
```

The ignored cases use FFmpeg and ffprobe on generated temporary files. They
inspect RGB frames and PCM samples without opening an audio device.
