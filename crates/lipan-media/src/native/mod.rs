use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{FrameError, VideoFrame};

mod audio;
mod video;

use audio::Audio;
pub use audio::AudioMix;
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

/// State of the primary timeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackState {
    /// Position is frozen. A seek can still deliver a preview frame.
    Paused,
    /// Wall time drives playback.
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
    looping: bool,
    mix: Option<AudioMix>,
    audio: Option<Audio>,
    video: Option<Video>,
    frame: Option<VideoFrame>,
}

impl MediaPlayer {
    /// Probe a trusted local file. No decoder or audio device starts yet.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self {
            source: Source::probe(path.as_ref())?,
            position: Duration::ZERO,
            last_tick: None,
            looping: false,
            mix: None,
            audio: None,
            video: None,
            frame: None,
        })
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

    /// Enable sound explicitly with a mix, or pass `None` to mute immediately.
    /// A playing timeline keeps its video decoder when the mix changes.
    pub fn set_audio(&mut self, mix: Option<AudioMix>) -> Result<()> {
        self.audio = None;
        self.mix = None;
        if self.last_tick.is_some() && mix.is_some() {
            // The caller can change the mix between ticks. Seek the new
            // soundtrack to the current time, including any loop boundary.
            self.tick()?;
            if self.last_tick.is_some() {
                self.audio = self.start_audio(mix.as_ref())?;
            }
        }
        self.mix = mix;
        Ok(())
    }

    fn start_audio(&self, mix: Option<&AudioMix>) -> Result<Option<Audio>> {
        match mix {
            Some(mix) => Audio::start(mix, &self.source, self.position),
            None => Ok(None),
        }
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
        let video = Video::start(&self.source, self.position, false)?;
        self.audio = self.start_audio(self.mix.as_ref())?;
        self.video = video;
        self.last_tick = Some(Instant::now());
        Ok(())
    }

    /// Stop sound and freeze the picture. If the first picture is still
    /// decoding, continue calling [`Self::tick`] until [`Self::needs_tick`] is false.
    pub fn pause(&mut self) {
        if let Some(last_tick) = self.last_tick.take() {
            self.position = self
                .position
                .saturating_add(last_tick.elapsed())
                .min(self.duration());
        }
        self.audio = None;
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
            self.video = Video::start(&self.source, self.position, true)?;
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
        if let Some(last_tick) = self.last_tick.as_mut() {
            let elapsed = now.saturating_duration_since(*last_tick);
            *last_tick = now;
            self.position = self.position.saturating_add(elapsed);
        }
        if let Some(audio) = &mut self.audio {
            audio.check()?;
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
                let remainder = self.position.as_nanos() % self.duration().as_nanos();
                self.position = Duration::new(
                    (remainder / 1_000_000_000) as u64,
                    (remainder % 1_000_000_000) as u32,
                );
                self.frame = None;
                self.play()?;
            } else {
                self.position = self.duration();
                self.pause();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
