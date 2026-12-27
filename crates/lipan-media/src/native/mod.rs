use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{FrameError, VideoFrame, Waveform};

mod audio;
mod video;

use audio::Audio;
pub use audio::{AudioMix, AudioSync};
use video::Video;

/// Failures opening, decoding or playing a local file.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MediaError {
    /// A process couldn't start. Check that the executable is on PATH.
    #[error("could not start {tool}: {source}")]
    Launch {
        /// Executable name.
        tool: &'static str,
        /// Operating system error.
        source: io::Error,
    },
    /// A file or process pipe failed.
    #[error("media I/O failed: {0}")]
    Io(#[from] io::Error),
    /// The file could not be probed or has no playable, finite timeline.
    #[error("expected a local audio or video file with a known positive duration")]
    InvalidSource,
    /// A loop region is reversed, too short or outside the file.
    #[error("expected a loop region of at least 250 ms inside the file")]
    InvalidRegion,
    /// Playback speed is non-finite or outside `0.25..=4.0`.
    #[error("expected a playback speed between 0.25 and 4.0")]
    InvalidSpeed,
    /// FFmpeg could not decode a stream.
    #[error("could not decode {0}")]
    Decode(&'static str),
    /// The audio device or player failed.
    #[error("ffplay could not play the audio mix")]
    Output,
    /// A frame could not be prepared.
    #[error(transparent)]
    Frame(#[from] FrameError),
}

/// Shorter passes leave too little time to start the next decoder.
const MIN_REGION: Duration = Duration::from_millis(250);
/// Lead time for the decoder that takes over when a region starts again.
const PREROLL: Duration = Duration::from_secs(1);

type Result<T> = std::result::Result<T, MediaError>;

fn local(path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize()?;
    if !path.is_file() {
        return Err(MediaError::InvalidSource);
    }
    Ok(path)
}

struct Source {
    path: PathBuf,
    duration: Duration,
    video: bool,
    audio: bool,
}

impl Source {
    fn probe(path: &Path) -> Result<Self> {
        let path = local(path)?;
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_entries",
                "stream=codec_type:stream_disposition=attached_pic:format=duration",
                "-of",
                "json",
                "-i",
            ])
            .arg(&path)
            .stdin(Stdio::null())
            .output()
            .map_err(|source| MediaError::Launch {
                tool: "ffprobe",
                source,
            })?;
        if !output.status.success() {
            return Err(MediaError::InvalidSource);
        }
        let info: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(|_| MediaError::InvalidSource)?;
        let streams = info["streams"]
            .as_array()
            .ok_or(MediaError::InvalidSource)?;
        let video = streams
            .iter()
            .any(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
        let audio = streams.iter().any(|s| s["codec_type"] == "audio");
        let duration = info["format"]["duration"]
            .as_str()
            .and_then(|d| d.parse().ok())
            .and_then(|s| Duration::try_from_secs_f64(s).ok())
            .filter(|d| !d.is_zero() && (video || audio))
            .ok_or(MediaError::InvalidSource)?;
        Ok(Self {
            path,
            duration,
            video,
            audio,
        })
    }
}

pub(crate) fn extract_waveform_file(
    path: &Path,
    bins: usize,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Waveform>> {
    if cancelled() {
        return Ok(None);
    }
    if bins == 0 {
        return Ok(Some(Waveform::empty()));
    }
    let source = Source::probe(path)?;
    if cancelled() {
        return Ok(None);
    }
    if !source.audio {
        return Ok(Some(Waveform::empty()));
    }
    audio::extract_waveform(&source.path, source.duration, bins, cancelled)
}

// Child does not clean up on drop. Own every process, including partial pipelines.
struct Process(Child);

impl Process {
    fn spawn(tool: &'static str, command: &mut Command) -> Result<Self> {
        command
            .stderr(Stdio::null())
            .spawn()
            .map(Self)
            .map_err(|source| MediaError::Launch { tool, source })
    }

    fn spawn_with_stderr(tool: &'static str, command: &mut Command) -> Result<Self> {
        command
            .spawn()
            .map(Self)
            .map_err(|source| MediaError::Launch { tool, source })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ffmpeg() -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-v", "error", "-xerror", "-filter_threads", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    command
}

fn input(command: &mut Command, path: &Path, position: Duration) {
    command
        .args(["-protocol_whitelist", "file", "-threads", "2", "-ss"])
        .arg(format!("{:.6}", position.as_secs_f64()))
        .arg("-i")
        .arg(path);
}

fn remainder(time: Duration, length: Duration) -> Duration {
    Duration::from_nanos_u128(time.as_nanos() % length.as_nanos())
}

fn media_delta(wall: Duration, speed: f64) -> Duration {
    if (speed - 1.0).abs() < 1e-9 || wall.is_zero() {
        return wall;
    }
    let nanos = (wall.as_nanos() as f64 * speed).round();
    if !nanos.is_finite() || nanos <= 0.0 {
        Duration::ZERO
    } else if nanos >= u128::MAX as f64 {
        Duration::MAX
    } else {
        Duration::from_nanos_u128(nanos as u128)
    }
}

/// State of the primary timeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackState {
    /// Position is frozen. A seek can still deliver a preview frame.
    Paused,
    /// Wall time (or the audio sink playhead when audible) drives playback.
    Playing,
    /// Reached the end. Play again to restart.
    Ended,
}

/// A local audio or video timeline. Starts paused with sound disabled.
///
/// Call [`Self::tick`] regularly while playing or awaiting a preview. Probing,
/// seeking and transport changes can start or stop child processes. Own this
/// object in a background command and send the UI cheap frame clones.
pub struct MediaPlayer {
    source: Source,
    position: Duration,
    last_tick: Option<Instant>,
    speed: f64,
    looping: bool,
    region: Option<Range<Duration>>,
    mix: Option<AudioMix>,
    audio: Option<Audio>,
    video: Option<Video>,
    // Decoder waiting at the start of the region.
    next: Option<Video>,
    frame: Option<VideoFrame>,
    #[cfg(test)]
    dummy_audio: bool,
}

impl MediaPlayer {
    /// Slowest supported playback speed (`0.25x`).
    pub const MIN_SPEED: f64 = 0.25;
    /// Fastest supported playback speed (`4.0x`).
    pub const MAX_SPEED: f64 = 4.0;

    /// Probe a trusted local file. No decoder or audio device starts yet.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::new(Source::probe(path.as_ref())?))
    }

    fn new(source: Source) -> Self {
        Self {
            source,
            position: Duration::ZERO,
            last_tick: None,
            speed: 1.0,
            looping: false,
            region: None,
            mix: None,
            audio: None,
            video: None,
            next: None,
            frame: None,
            #[cfg(test)]
            dummy_audio: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn use_dummy_audio(&mut self) {
        self.dummy_audio = true;
    }

    fn is_dummy_audio(&self) -> bool {
        #[cfg(test)]
        {
            self.dummy_audio
        }
        #[cfg(not(test))]
        {
            false
        }
    }

    /// Length of the primary file, independent of additional audio tracks.
    pub fn duration(&self) -> Duration {
        self.source.duration
    }

    /// Whether there is video beyond any attached cover art.
    pub fn has_video(&self) -> bool {
        self.source.video
    }

    /// Whether the primary file has an audio stream.
    pub fn has_audio(&self) -> bool {
        self.source.audio
    }

    /// Position sampled on the last tick or transport operation.
    pub fn position(&self) -> Duration {
        self.position
    }

    /// Current playback speed multiplier (`1.0` by default).
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Adjust playback speed for both video and audio (`0.25..=4.0`).
    ///
    /// Preserves play/pause state and keeps the current picture visible until
    /// the next frame arrives. Fails with [`MediaError::InvalidSpeed`], keeping
    /// the previous speed, when out of range or non-finite.
    pub fn set_speed(&mut self, speed: f64) -> Result<()> {
        if !speed.is_finite() || !(Self::MIN_SPEED..=Self::MAX_SPEED).contains(&speed) {
            return Err(MediaError::InvalidSpeed);
        }
        if self.last_tick.is_some() {
            // Commit elapsed media time under the previous speed first.
            self.tick()?;
        }
        if (self.speed - speed).abs() < 1e-9 {
            return Ok(());
        }
        self.speed = speed;
        self.next = None;
        if self.last_tick.is_some() {
            self.restart_audio()?;
            if self
                .video
                .as_ref()
                .is_some_and(|video| !video.matches_speed(self.speed))
            {
                self.video = None;
                self.video = Video::start(&self.source, self.position, false, self.speed)?;
            }
        }
        Ok(())
    }

    /// Latest observed synchronization status between the playback clock and the audio sink.
    ///
    /// Returns `None` while muted, paused, or before the audio sink emits its first
    /// playhead sample.
    pub fn audio_sync(&self) -> Option<AudioSync> {
        self.audio.as_ref().and_then(Audio::sync_status)
    }

    /// Extract a peak waveform envelope from the primary file's audio stream.
    ///
    /// Returns an empty waveform when the file has no audio stream or `bins == 0`.
    pub fn waveform(&self, bins: usize) -> Result<Waveform> {
        if !self.source.audio || bins == 0 {
            return Ok(Waveform::empty());
        }
        Ok(
            audio::extract_waveform(&self.source.path, self.source.duration, bins, || false)?
                .unwrap_or_default(),
        )
    }

    /// Current transport state.
    pub fn state(&self) -> PlaybackState {
        if self.last_tick.is_some() {
            PlaybackState::Playing
        } else if self.position == self.duration() {
            PlaybackState::Ended
        } else {
            PlaybackState::Paused
        }
    }

    /// Keep ticking while the timeline is playing or a picture is still due.
    pub fn needs_tick(&self) -> bool {
        self.last_tick.is_some() || self.video.is_some()
    }

    /// The latest frame, if available.
    pub fn frame(&self) -> Option<&VideoFrame> {
        self.frame.as_ref()
    }

    /// Repeat at the end of the primary file.
    pub fn set_looping(&mut self, value: bool) {
        self.looping = value;
    }

    /// Whether playback wraps around at the end.
    pub fn looping(&self) -> bool {
        self.looping
    }

    /// Repeat the half-open region `start..end`, or pass `None` to clear it.
    ///
    /// Playback that reaches the end from inside or before the region jumps to
    /// its start, whether or not [`Self::looping`] is set. A position outside
    /// the region moves to its start now, preserving play/pause. A paused
    /// player without a picture requests a preview. Later seeks
    /// can still leave the region, and playing from its end or beyond continues
    /// to the end of the file. The region survives seek and stop.
    ///
    /// Both ends are clamped to the file. The start is exact and the length is
    /// rounded down to a millisecond, forgiving a shortfall below 1 µs.
    /// Fails with [`MediaError::InvalidRegion`], keeping the previous region,
    /// when fewer than 250 ms remain.
    pub fn set_loop_region(&mut self, region: Option<Range<Duration>>) -> Result<()> {
        let region = region.map(|r| self.checked_region(r)).transpose()?;
        if self.last_tick.is_some() {
            // Finish the elapsed time under the previous region first.
            self.tick()?;
        }
        let changed = self.region != region;
        if changed {
            self.next = None;
            self.region = region;
        }
        if let Some(region) = &self.region
            && !region.contains(&self.position)
        {
            return self.seek(region.start);
        }
        if self.region.is_some()
            && self.last_tick.is_none()
            && self.frame.is_none()
            && self.video.is_none()
        {
            // Nothing is shown or on its way, as after open or stop.
            return self.seek(self.position);
        }
        if changed && self.last_tick.is_some() {
            self.restart_audio()?;
        }
        Ok(())
    }

    fn checked_region(&self, region: Range<Duration>) -> Result<Range<Duration>> {
        // Keep the start exact, since rounding it down could begin with the
        // picture before. A whole number of milliseconds is a whole number of
        // 48 kHz samples, so passes never drift through rounding. The margin
        // absorbs nanoseconds lost when stepping by a fraction such as 1 s / 24.
        let start = region.start.min(self.duration());
        let mut length = region.end.min(self.duration()).saturating_sub(start);
        length += Duration::from_micros(1);
        length -= Duration::from_nanos(u64::from(length.subsec_nanos() % 1_000_000));
        if length < MIN_REGION {
            return Err(MediaError::InvalidRegion);
        }
        Ok(start..(start + length).min(self.duration()))
    }

    /// The effective region being repeated, if any.
    pub fn loop_region(&self) -> Option<Range<Duration>> {
        self.region.clone()
    }

    /// The region whose end lies ahead of the current position.
    fn region_ahead(&self) -> Option<&Range<Duration>> {
        self.region.as_ref().filter(|r| self.position < r.end)
    }

    /// Enable sound explicitly with a mix, or pass `None` to mute immediately.
    /// A playing timeline keeps its video decoder when the mix changes.
    pub fn set_audio(&mut self, mix: Option<AudioMix>) -> Result<()> {
        self.audio = None;
        self.mix = None;
        if self.last_tick.is_some() && mix.is_some() {
            // The caller can change the mix between ticks. Seek the new
            // soundtrack to the current time, including any loop boundary.
            self.tick()?;
            if let Some(now) = self.last_tick {
                self.audio = self.start_audio(mix.as_ref(), now)?;
            }
        }
        self.mix = mix;
        Ok(())
    }

    fn start_audio(&self, mix: Option<&AudioMix>, now: Instant) -> Result<Option<Audio>> {
        match mix {
            Some(mix) => Audio::start(
                mix,
                &self.source,
                self.position,
                self.region_ahead(),
                self.speed,
                now,
                self.is_dummy_audio(),
            ),
            None => Ok(None),
        }
    }

    fn restart_audio(&mut self) -> Result<()> {
        // Silence the old mix before the new one opens the device.
        self.audio = None;
        let now = self.last_tick.unwrap_or_else(Instant::now);
        self.audio = self.start_audio(self.mix.as_ref(), now)?;
        Ok(())
    }

    /// Start, resume, or replay from the beginning after reaching the end.
    pub fn play(&mut self) -> Result<()> {
        if self.last_tick.is_some() {
            return Ok(());
        }
        if self.position == self.duration() {
            self.position = Duration::ZERO;
            self.frame = None;
        }
        self.video = None;
        let now = Instant::now();
        let video = Video::start(&self.source, self.position, false, self.speed)?;
        self.audio = self.start_audio(self.mix.as_ref(), now)?;
        self.video = video;
        self.last_tick = Some(now);
        Ok(())
    }

    /// Stop sound and freeze the picture. If the first picture is still
    /// decoding, continue calling [`Self::tick`] until [`Self::needs_tick`] is false.
    pub fn pause(&mut self) {
        self.pause_at(Instant::now());
    }

    fn pause_at(&mut self, now: Instant) {
        if let Some(last_tick) = self.last_tick.take() {
            // Stay inside the region when its end passed since the last tick.
            // This keeps the visible picture, and playing again still repeats.
            let limit = self.region_ahead().map_or(self.duration(), |region| {
                region.end - Duration::from_nanos(1)
            });
            let out_dt = if let Some(audio) = &mut self.audio {
                audio.advance_clock(now)
            } else {
                now.saturating_duration_since(last_tick)
            };
            let elapsed = media_delta(out_dt, self.speed);
            self.position = self.position.saturating_add(elapsed).min(limit);
        }
        self.audio = None;
        self.next = None;
        if self.frame.is_some() {
            self.video = None;
        }
    }

    /// Seek on all tracks, preserving play/pause. A paused seek requests one
    /// preview. Positions past the end clamp to the end.
    pub fn seek(&mut self, position: Duration) -> Result<()> {
        let playing = self.last_tick.is_some();
        self.stop();
        self.position = position.min(self.duration());
        if playing && self.position < self.duration() {
            self.play()
        } else {
            self.video = Video::start(&self.source, self.position, true, self.speed)?;
            Ok(())
        }
    }

    /// Stop, clear the frame and rewind.
    pub fn stop(&mut self) {
        self.pause();
        self.video = None;
        self.frame = None;
        self.position = Duration::ZERO;
    }

    /// Advance the clock, consume due frames without waiting for a decode,
    /// and handle end, loop and process failures. Errors pause playback.
    pub fn tick(&mut self) -> Result<()> {
        let result = self.tick_at(Instant::now());
        if result.is_err() {
            self.pause();
            self.video = None;
        }
        result
    }

    fn tick_at(&mut self, now: Instant) -> Result<()> {
        if let Some(audio) = &mut self.audio {
            audio.check()?;
        }
        if let Some(last_tick) = self.last_tick.as_mut() {
            let wall_dt = now.saturating_duration_since(*last_tick);
            *last_tick = now;
            let out_dt = if let Some(audio) = &mut self.audio {
                audio.advance_clock(now)
            } else {
                wall_dt
            };
            let elapsed = media_delta(out_dt, self.speed);
            let region = self.region_ahead().cloned();
            self.position = self.position.saturating_add(elapsed);
            if let Some(region) = region {
                self.repeat_region(&region)?;
            }
        }
        if let Some(video) = &mut self.video
            && (video.poll(self.position, &mut self.frame)?
                || (self.last_tick.is_none() && self.frame.is_some()))
        {
            self.video = None;
        }
        if self.last_tick.is_some() && self.position >= self.duration() {
            self.last_tick = None;
            self.audio = None;
            if self.looping {
                self.position = remainder(self.position, self.duration());
                self.frame = None;
                self.play()?;
            } else {
                self.position = self.duration();
                self.pause();
            }
        }
        Ok(())
    }

    /// Jump back at the end of the region. Runs before frames are consumed,
    /// so a late tick never shows a picture from beyond the region.
    fn repeat_region(&mut self, region: &Range<Duration>) -> Result<()> {
        let preroll = media_delta(PREROLL, self.speed);
        if self.position >= region.end {
            let late = remainder(self.position - region.end, region.end - region.start);
            self.position = region.start + late;
            self.frame = None;
            self.video = None;
            // After a long stall, decoding from the new position is quicker
            // than catching up from the start of the region.
            self.video = match self.next.take().filter(|_| late < preroll) {
                Some(video) => Some(video),
                None => Video::start(&self.source, self.position, false, self.speed)?,
            };
            if !self.audio.as_ref().is_some_and(Audio::repeats) {
                self.restart_audio()?;
            }
        }
        if self.next.is_none() && self.position.saturating_add(preroll) >= region.end {
            self.next = Video::start(&self.source, region.start, false, self.speed)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
