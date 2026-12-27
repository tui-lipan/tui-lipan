# lipan-media

Display RGB frames, peak waveforms, and interactive seek/scrub timelines in a
tui-lipan app, or play a local video or audio file with adjustable playback
speed and a synchronized set of soundtracks. The companion crate owns its
public API. Adding a normal dependency on `tui-lipan` alone leaves media
disabled.

## Try it

Run from a [framework](https://github.com/tui-lipan/tui-lipan) checkout. The gradient and waveform example needs no external programs.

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

The player starts **muted**. Space pauses or resumes. Click or drag the
waveform timeline (or press Left and Right) to seek and scrub, Home rewinds,
`[` and `]` adjust playback speed (`0` resets to `1.00×`), L toggles repeat,
M toggles sound at 30% volume, C switches the picture to colored text, and Q
or Escape exits. To repeat a part, press A at its start and B at its end. X
clears the region, Home returns to its start, and comma and period pause and
step by one picture. With a second file the example gives the primary
soundtrack 60% and the second 40%.

## Use in a component

```sh
cargo add tui-lipan lipan-media
```

`lipan-media` shares its version with tui-lipan. Keep both on the same release
series, since the views convert into that series' `Element`.

```rust
use lipan_media::{TimelineView, VideoFrame, VideoView, Waveform};
use std::time::Duration;
use tui_lipan::{Callback, Element, VStack};

fn player_surface(
    frame: Option<&VideoFrame>,
    waveform: Option<&Waveform>,
    position: Duration,
    duration: Duration,
    on_seek: Callback<Duration>,
    cols: u16,
    rows: u16,
) -> Element {
    VStack::new()
        .child(
            VideoView::new(frame)
                .size(cols, rows.saturating_sub(3).max(1))
                .alt("Camera facing the stage"),
        )
        .child(
            TimelineView::new(position, duration)
                .waveform(waveform)
                .size(cols, 3)
                .label("Playback timeline")
                .on_seek(on_seek),
        )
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

### Waveform and timeline controls

`Waveform` stores an immutable, cheaply cloned `Arc<[f32]>` of normalized peaks
(`0.0..=1.0`). Construct one anywhere (including wasm) with
`Waveform::from_peaks` or `Waveform::from_pcm_i16`, or extract one from a
local file on native targets with `Waveform::extract(path, bins)`,
`Waveform::extract_cancellable(path, bins, cancelled)`, or
`MediaPlayer::waveform(bins)`. Extraction streams mono 8 kHz PCM from FFmpeg in
`O(bins)` memory, stops early and reaps FFmpeg when cancelled, and returns an
empty waveform when the file has no audio stream.

`TimelineView` renders a seekable progress rail or multi-row peak waveform with
a playhead indicator and optional A–B loop highlight:

- Click anywhere on the track to emit `on_seek(Duration)` and focus the control.
- Drag across the track to scrub continuously. When `on_scrub(Callback<Duration>)`
  is set alongside `on_seek`, drag motion emits live `on_scrub` updates and
  release commits `on_seek`; when only `on_seek` is set, dragging emits
  `on_seek` directly.
- While focused, `Left`/`Right` step by `step` (default 5 s), `Shift+Left`/
  `Shift+Right` step by `fine_step` (default 1 s), `PageUp`/`PageDown` step by
  `4 × step`, `Home` jumps to the start (or the active A–B loop start), and
  `End` jumps to the end. Other keys bubble up so app transport shortcuts keep
  working.
- Exposes `SemanticRole::Slider` and the authored `.label(...)` to automation
  and assistive technology on both native and wasm hosts.

## Drive a player

```rust,no_run
use lipan_media::{AudioMix, MediaError, MediaPlayer, PlaybackState, VideoFrame};
use std::time::Duration;

fn play(mut present: impl FnMut(Option<VideoFrame>) -> bool) -> Result<(), MediaError> {
    let mut player = MediaPlayer::open("movie.mkv")?;
    let mix = AudioMix::new(60).track("commentary.wav", 40).volume(30);
    player.set_audio(Some(mix))?;
    player.set_speed(1.25)?;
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
for the control channel, cancellation, asynchronous waveform loading and at
most one outstanding UI update. Call `tick()` about every 20–40 ms during
playback and while awaiting a paused preview. `needs_tick()` covers both
states. When muted, the player reads a monotonic wall clock. When audible, the
clock tracks the audio sink's output playhead (see
[Audio synchronization](#audio-synchronization)). Late ticks skip past due
pictures and carry elapsed time across loops. The UI can keep its own refresh
rate. `position()` returns the last sampled time.

- `open` probes the file and starts paused at zero. `play` resumes or restarts
  after the end. `pause` freezes the picture. `stop` clears it and rewinds.
- `set_speed(f64)` adjusts playback speed for both video and audio across
  `0.25..=4.0` (`MediaPlayer::MIN_SPEED..=MediaPlayer::MAX_SPEED`). Non-finite
  or out-of-range values return `MediaError::InvalidSpeed` without changing the
  active speed. Audio uses pitch-preserving chained FFmpeg `atempo` filters
  (omitted at `1.0×` for sample-exact output). Above `1.0×`, video decode rate
  scales down (`24 / speed`, floor 6 fps) so wall-time decode and PNG work stays
  capped at 24 fps while keeping smooth 24 media fps at `<= 1.0×`.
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
- `MediaError` reports probe, launch, I/O and playback failures. Drop and stop
  release all child processes. Pausing before a first picture lets it finish
  decoding on subsequent ticks. A failed tick pauses the player. Missing
  programs are reported when the operation first needs them.

## Audio synchronization

Native playback samples the first non-cover video stream at up to 24 fps and
640 × 360 pixels with a two-frame queue. FFmpeg mixes to 48 kHz stereo PCM and
pipes WAV into `ffplay`.

When sound is enabled, `MediaPlayer` reads `ffplay -stats` playhead updates
from stderr on a dedicated reader thread (preventing pipe backpressure) and
corrects both startup latency and long-term clock drift:

- **Startup latency hold**: after starting audio, the timeline holds for up to
  250 ms waiting for `ffplay`'s first finite playhead reading (including
  negative hardware-buffer prefill values) so video does not race ahead while
  the OS audio device opens. If no status arrives within 250 ms, playback falls
  back seamlessly to the monotonic wall clock.
- **Drift and xrun correction**: an EWMA estimates the pipeline offset between
  `ffplay`'s hardware-compensated audio clock and monotonic wall time. Drift
  within a ±15 ms deadband passes through without jitter. Larger drift is
  corrected monotonically (slewing between 0.5× and 1.5×, or pausing
  advancement when video runs >80 ms ahead, never stepping backwards within a
  pass), while large caller stalls (>250 ms behind) snap forward immediately.
- **Observability**: `MediaPlayer::audio_sync()` returns `Some(AudioSync)` once
  the sink reports a playhead, exposing `playhead()`, `offset_ms()`, and
  `drift_ms()`.
- **Precision** depends on the interval between status updates and the
  resolution of the reported clock. The 15 ms deadband is a correction
  threshold. Physical output latency can be higher, particularly with
  Bluetooth codecs or external DAC buffers. Process restarts at seeks, mix
  changes, speed changes or unbuffered loops can introduce a short gap.

On wasm, supply frames and waveforms from the host and handle transport and
audio there.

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
  without a gap in one FFmpeg process, using up to about 23 MB (and when
  `speed != 1.0`, the continuous looped stream passes through `atempo` so joins
  stay smooth). Longer regions and a lead-in restart the mix at the boundary,
  with the short gap described above. Long sessions stay aligned via the
  audio sink playhead correction described in
  [Audio synchronization](#audio-synchronization).
- A second video decoder waits at the start during the last wall-clock second
  of each pass, so the first picture is normally ready at the jump. On a slow
  machine or with short regions the placeholder can show briefly.

## Headless checks

```sh
cargo test -p lipan-media
cargo test -p lipan-media --lib -- --ignored
cargo check -p lipan-media --lib --target wasm32-unknown-unknown --features tui-lipan/web
```

The ignored cases use FFmpeg, ffprobe and `ffplay` with `SDL_AUDIODRIVER=dummy`
on generated temporary test patterns. They inspect RGB frames, PCM samples,
extracted waveforms and playhead sync without opening a real audio device.
