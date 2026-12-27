use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::Waveform;

use super::{MediaError, Process, Result, Source, ffmpeg, input, local};

// Repeating inside the mixer avoids a gap, but holds the region in memory.
// A minute of float stereo is about 23 MB. Longer regions restart the mix.
const MAX_BUFFERED: Duration = Duration::from_secs(60);
const WAVEFORM_RATE: u32 = 8_000;
const MAX_WAVEFORM_BINS: usize = 4_096;

// Audio-clock synchronization parameters.
//
// `ffplay -stats` reports SDL's hardware-compensated audio clock at 10 ms
// resolution roughly every 30 ms. Holding startup briefly avoids racing video
// ahead while the OS audio device opens; falling back after STARTUP_HOLD keeps
// playback moving even if a sink emits no status lines.
pub(super) const STARTUP_HOLD: Duration = Duration::from_millis(250);
const STALE_SAMPLE: Duration = Duration::from_millis(500);
const DEADBAND_SECS: f64 = 0.015;
const HOLD_LIMIT_SECS: f64 = 0.080;
const SLEW_LIMIT_SECS: f64 = 0.250;
const OFFSET_EWMA_ALPHA: f64 = 0.25;
const OFFSET_SNAP_SECS: f64 = 0.250;

/// Whether one mixer process can repeat the region from this position.
fn can_buffer(region: &Range<Duration>, position: Duration) -> bool {
    region.contains(&position) && region.end - region.start <= MAX_BUFFERED
}

/// Nearest 48 kHz sample.
fn samples(time: Duration) -> u128 {
    (time.as_nanos() * 48_000 + 500_000_000) / 1_000_000_000
}

/// Build an FFmpeg `atempo` filter chain keeping each stage inside `0.5..=2.0`.
/// Returns `None` at `1.0x` so normal-speed output stays sample-exact.
pub(super) fn atempo_chain(speed: f64) -> Option<String> {
    if (speed - 1.0).abs() < 1e-6 {
        return None;
    }
    let mut rem = speed;
    let mut stages = Vec::new();
    while rem > 2.0 {
        stages.push("atempo=2".to_string());
        rem /= 2.0;
    }
    while rem < 0.5 {
        stages.push("atempo=0.5".to_string());
        rem /= 0.5;
    }
    stages.push(format!("atempo={rem:.6}"));
    Some(stages.join(","))
}

/// Observed synchronization state between the player clock and the audio sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioSync {
    playhead: Duration,
    offset_ms: i64,
    drift_ms: i64,
}

impl AudioSync {
    /// Latest non-negative output playhead reported by the audio sink since audio started.
    pub fn playhead(&self) -> Duration {
        self.playhead
    }

    /// Estimated audio pipeline offset relative to monotonic wall time, in milliseconds.
    ///
    /// Negative values indicate that audible output lags the wall clock (for
    /// example due to startup and hardware buffer latency).
    pub fn offset_ms(&self) -> i64 {
        self.offset_ms
    }

    /// Remaining signed drift between the player clock and the audio playhead, in milliseconds.
    ///
    /// Positive values mean the audio sink is ahead of the player clock;
    /// negative values mean audio is behind.
    pub fn drift_ms(&self) -> i64 {
        self.drift_ms
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ClockSample {
    pub(super) secs: f64,
    pub(super) at: Instant,
}

/// Monotonic drift and startup-latency corrector driven by observed sink playhead samples.
pub(super) struct AudioClock {
    started_at: Instant,
    last_wall: Instant,
    synced_out: Duration,
    smoothed_offset_secs: Option<f64>,
    last_sample: Option<ClockSample>,
    last_drift_ms: i64,
}

impl AudioClock {
    pub(super) fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            last_wall: started_at,
            synced_out: Duration::ZERO,
            smoothed_offset_secs: None,
            last_sample: None,
            last_drift_ms: 0,
        }
    }

    pub(super) fn status(&self) -> Option<AudioSync> {
        let sample = self.last_sample?;
        let offset_secs = self.smoothed_offset_secs?;
        Some(AudioSync {
            playhead: Duration::from_secs_f64(sample.secs.max(0.0)),
            offset_ms: (offset_secs * 1000.0).round() as i64,
            drift_ms: self.last_drift_ms,
        })
    }

    /// Advance the synchronized output clock to `now` using the latest observed sink sample.
    ///
    /// Returns the non-negative output duration step to apply to the timeline.
    pub(super) fn advance(
        &mut self,
        now: Instant,
        latest: Option<ClockSample>,
        sink_exited: bool,
    ) -> Duration {
        let wall_dt = now.saturating_duration_since(self.last_wall);
        self.last_wall = now;

        if let Some(sample) = latest {
            let is_new = self
                .last_sample
                .is_none_or(|prev| prev.at != sample.at || (prev.secs - sample.secs).abs() > 1e-9);
            if is_new {
                let wall_at_sample = sample
                    .at
                    .saturating_duration_since(self.started_at)
                    .as_secs_f64();
                let raw_offset = sample.secs - wall_at_sample;
                self.smoothed_offset_secs = Some(match self.smoothed_offset_secs {
                    Some(prev) if (raw_offset - prev).abs() <= OFFSET_SNAP_SECS => {
                        prev * (1.0 - OFFSET_EWMA_ALPHA) + raw_offset * OFFSET_EWMA_ALPHA
                    }
                    _ => raw_offset,
                });
                self.last_sample = Some(sample);
            }
        }

        let Some(offset_secs) = self.smoothed_offset_secs else {
            // Wait briefly for the audio device to emit its first playhead reading
            // so video does not jump ahead of sample 0 during device startup.
            if !sink_exited && now.saturating_duration_since(self.started_at) < STARTUP_HOLD {
                return Duration::ZERO;
            }
            self.synced_out = self.synced_out.saturating_add(wall_dt);
            return wall_dt;
        };

        let sample_age = self
            .last_sample
            .map_or(Duration::MAX, |s| now.saturating_duration_since(s.at));
        if sample_age > STALE_SAMPLE {
            self.synced_out = self.synced_out.saturating_add(wall_dt);
            return wall_dt;
        }

        let est_out_secs =
            (now.saturating_duration_since(self.started_at).as_secs_f64() + offset_secs).max(0.0);
        let current_secs = self.synced_out.as_secs_f64();
        let dt_secs = wall_dt.as_secs_f64();
        let projected_secs = current_secs + dt_secs;
        let residual = est_out_secs - projected_secs;

        let step_secs = if est_out_secs == 0.0 {
            0.0
        } else if residual.abs() <= DEADBAND_SECS {
            dt_secs
        } else if residual > 0.0 {
            if residual > SLEW_LIMIT_SECS {
                (est_out_secs - current_secs).max(0.0)
            } else {
                dt_secs + residual.min(dt_secs * 0.5)
            }
        } else {
            let ahead = -residual;
            if ahead > HOLD_LIMIT_SECS {
                0.0
            } else {
                (dt_secs - ahead.min(dt_secs * 0.5)).max(0.0)
            }
        };

        let step = Duration::from_secs_f64(step_secs.max(0.0));
        self.synced_out = self.synced_out.saturating_add(step);
        self.last_drift_ms =
            ((est_out_secs - self.synced_out.as_secs_f64()) * 1000.0).round() as i64;
        step
    }
}

/// Parse one `\r`- or `\n`-delimited status record from `ffplay -stats` stderr.
///
/// Expects lines of the form `<seconds> M-A: ...`, `<seconds> A-V: ...`, or
/// `<seconds>   : ...` (with optional ANSI erase sequences), ignoring `nan`
/// and non-status messages.
pub(super) fn parse_ffplay_clock_line(raw: &str) -> Option<f64> {
    let cleaned = strip_ansi_csi(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.split_whitespace();
    let value = parts.next()?;
    let tag = parts.next()?;
    if !matches!(tag, "M-A:" | "A-V:" | ":") {
        return None;
    }
    let secs = value.parse::<f64>().ok()?;
    secs.is_finite().then_some(secs)
}

fn strip_ansi_csi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Extract a normalized peak waveform from `path`'s first audio stream using O(bins) RAM.
///
/// Checks `cancelled` before spawning and on each streamed chunk; returning early drops
/// [`Process`], which immediately kills and reaps FFmpeg.
pub(super) fn extract_waveform(
    path: &Path,
    duration: Duration,
    bins: usize,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Waveform>> {
    if cancelled() {
        return Ok(None);
    }
    if bins == 0 || duration.is_zero() {
        return Ok(Some(Waveform::empty()));
    }
    let bins = bins.min(MAX_WAVEFORM_BINS);
    let mut command = ffmpeg();
    command
        .args(["-protocol_whitelist", "file", "-threads", "2", "-i"])
        .arg(path)
        .args([
            "-vn",
            "-sn",
            "-dn",
            "-map",
            "0:a:0",
            "-ac",
            "1",
            "-ar",
            &WAVEFORM_RATE.to_string(),
            "-f",
            "s16le",
            "pipe:1",
        ]);
    let mut process = Process::spawn("ffmpeg", &mut command)?;
    let mut stdout = process.0.stdout.take().ok_or(MediaError::Decode("audio"))?;
    let total_samples = ((duration.as_secs_f64() * f64::from(WAVEFORM_RATE)).ceil() as u64).max(1);
    let mut peaks = vec![0.0f32; bins];
    let mut buf = [0u8; 16 * 1024];
    let mut carry: Option<u8> = None;
    let mut sample_idx: u64 = 0;

    loop {
        if cancelled() {
            // Returning drops `process`, killing and reaping ffmpeg immediately.
            return Ok(None);
        }
        let n = stdout.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut slice = &buf[..n];
        if let Some(prev) = carry.take() {
            let sample = i16::from_le_bytes([prev, slice[0]]);
            record_sample(&mut peaks, sample_idx, total_samples, sample);
            sample_idx += 1;
            slice = &slice[1..];
        }
        let (pairs, rem) = slice.as_chunks::<2>();
        for &[lo, hi] in pairs {
            let sample = i16::from_le_bytes([lo, hi]);
            record_sample(&mut peaks, sample_idx, total_samples, sample);
            sample_idx += 1;
        }
        if let Some(&last) = rem.first() {
            carry = Some(last);
        }
    }

    if cancelled() {
        return Ok(None);
    }
    let status = process.0.wait()?;
    if !status.success() {
        return Err(MediaError::Decode("audio"));
    }
    Ok(Some(Waveform::from_peaks(peaks)))
}

fn record_sample(peaks: &mut [f32], sample_idx: u64, total_samples: u64, sample: i16) {
    let bins = peaks.len() as u128;
    let bin = ((u128::from(sample_idx) * bins) / u128::from(total_samples)).min(bins - 1) as usize;
    let amp = f32::from(sample.unsigned_abs()) / 32768.0;
    if amp > peaks[bin] {
        peaks[bin] = amp;
    }
}

/// A primary soundtrack and optional simultaneous local tracks. Every gain
/// is a linear percentage clamped to 100. Leave headroom to avoid clipping.
#[derive(Clone, Debug)]
pub struct AudioMix {
    source: u8,
    tracks: Vec<(PathBuf, u8)>,
    volume: u8,
}

impl AudioMix {
    /// Set the primary file's gain. Use zero to replace its soundtrack.
    pub fn new(source_percent: u8) -> Self {
        Self {
            source: source_percent.min(100),
            tracks: vec![],
            volume: 100,
        }
    }

    /// Add another file's first audio stream aligned to the same time zero.
    pub fn track(mut self, path: impl Into<PathBuf>, percent: u8) -> Self {
        self.tracks.push((path.into(), percent.min(100)));
        self
    }

    /// Adjust the entire mix, without changing relative track levels.
    pub fn volume(mut self, percent: u8) -> Self {
        self.volume = percent.min(100);
        self
    }

    /// Mix from `position` to the end of the file or the region ahead at `speed`.
    /// A region that fits in memory repeats until the process is stopped.
    fn command(
        &self,
        source: &Source,
        position: Duration,
        region: Option<&Range<Duration>>,
        speed: f64,
    ) -> Result<Option<Command>> {
        if self.volume == 0 {
            return Ok(None);
        }
        let buffered = region.filter(|r| can_buffer(r, position));
        let start = buffered.map_or(position, |r| r.start);
        let mut command = ffmpeg();
        let mut filter = String::new();
        let mut labels = String::new();
        let primary = std::iter::once((&source.path, &self.source)).filter(|_| source.audio);
        let tracks = primary.chain(self.tracks.iter().map(|(path, gain)| (path, gain)));
        let mut count = 0;
        for (path, &gain) in tracks {
            if gain == 0 {
                continue;
            }
            input(&mut command, &local(path)?, start);
            filter.push_str(&format!("[{count}:a:0]volume={gain}/100[a{count}];"));
            labels.push_str(&format!("[a{count}]"));
            count += 1;
        }
        if count == 0 {
            return Ok(None);
        }
        let mut graph = format!(
            "{filter}{labels}amix=inputs={count}:normalize=0:duration=longest,volume={}/100,apad",
            self.volume
        );
        if let Some(region) = buffered {
            // Buffer the whole region in media time even when starting partway through it,
            // then time-stretch the continuous stream so loop joins stay glitch-free.
            let size = samples(region.end - region.start);
            let skip = samples(position - region.start);
            graph.push_str(&format!(
                ",aresample=48000,atrim=end_sample={size},aloop=loop=-1:size={size},\
                 atrim=start_sample={skip},asetpts=N/SR/TB"
            ));
        }
        if let Some(tempo) = atempo_chain(speed) {
            graph.push(',');
            graph.push_str(&tempo);
        }
        graph.push_str("[out]");
        command
            .args(["-filter_complex_threads", "1", "-filter_complex"])
            .arg(graph)
            .args(["-map", "[out]"]);
        if buffered.is_none() {
            let end = region.map_or(source.duration, |r| r.end);
            let output_secs = end.saturating_sub(position).as_secs_f64() / speed;
            command.arg("-t").arg(format!("{output_secs:.6}"));
        }
        command.args([
            "-ar",
            "48000",
            "-ac",
            "2",
            "-c:a",
            "pcm_s16le",
            "-f",
            "wav",
            "pipe:1",
        ]);
        Ok(Some(command))
    }
}

pub(super) struct Audio {
    mixer: Process,
    sink: Process,
    repeats: bool,
    mixer_exited: bool,
    sink_exited: bool,
    latest_sample: Arc<Mutex<Option<ClockSample>>>,
    clock: AudioClock,
}

impl Audio {
    pub(super) fn start(
        mix: &AudioMix,
        source: &Source,
        position: Duration,
        region: Option<&Range<Duration>>,
        speed: f64,
        started_at: Instant,
        dummy_audio: bool,
    ) -> Result<Option<Self>> {
        let Some(mut command) = mix.command(source, position, region, speed)? else {
            return Ok(None);
        };
        let mut mixer = Process::spawn("ffmpeg", &mut command)?;
        let pipe = mixer.0.stdout.take().ok_or(MediaError::Decode("audio"))?;
        let mut sink_cmd = Command::new("ffplay");
        sink_cmd
            .args([
                "-v",
                "error",
                "-stats",
                "-nodisp",
                "-autoexit",
                "-probesize",
                "32",
                "-analyzeduration",
                "1",
                "-f",
                "wav",
                "-i",
                "pipe:0",
            ])
            .stdin(pipe)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if dummy_audio {
            sink_cmd
                .env("SDL_AUDIODRIVER", "dummy")
                .env("SDL_VIDEODRIVER", "dummy");
        }
        let mut sink = Process::spawn_with_stderr("ffplay", &mut sink_cmd)?;
        let latest_sample = Arc::new(Mutex::new(None));
        if let Some(stderr) = sink.0.stderr.take() {
            let shared = Arc::clone(&latest_sample);
            let _ = thread::Builder::new()
                .name("lipan-audio-clock".into())
                .spawn(move || read_ffplay_clock(stderr, shared));
        }
        Ok(Some(Self {
            mixer,
            sink,
            repeats: region.is_some_and(|r| can_buffer(r, position)),
            mixer_exited: false,
            sink_exited: false,
            latest_sample,
            clock: AudioClock::new(started_at),
        }))
    }

    /// Whether the mix repeats its region without a restart.
    pub(super) fn repeats(&self) -> bool {
        self.repeats
    }

    /// Advance the audio-synced output clock to `now` and return the step to apply.
    pub(super) fn advance_clock(&mut self, now: Instant) -> Duration {
        let latest = self.latest_sample.lock().ok().and_then(|guard| *guard);
        self.clock.advance(now, latest, self.sink_exited)
    }

    /// Latest observed synchronization status, once the sink has reported a playhead.
    pub(super) fn sync_status(&self) -> Option<AudioSync> {
        self.clock.status()
    }

    pub(super) fn check(&mut self) -> Result<()> {
        if !self.sink_exited
            && let Some(status) = self.sink.0.try_wait()?
        {
            self.sink_exited = true;
            if !status.success() || self.repeats {
                return Err(MediaError::Output);
            }
        }
        if !self.mixer_exited
            && let Some(status) = self.mixer.0.try_wait()?
        {
            self.mixer_exited = true;
            if !status.success() {
                return Err(MediaError::Decode("audio"));
            }
        }
        Ok(())
    }
}

fn read_ffplay_clock(mut stderr: impl Read, shared: Arc<Mutex<Option<ClockSample>>>) {
    let mut buf = [0u8; 512];
    let mut line = Vec::with_capacity(128);
    while let Ok(n) = stderr.read(&mut buf) {
        if n == 0 {
            break;
        }
        for &byte in &buf[..n] {
            if byte == b'\r' || byte == b'\n' {
                if !line.is_empty() {
                    if let Ok(text) = std::str::from_utf8(&line)
                        && let Some(secs) = parse_ffplay_clock_line(text)
                        && let Ok(mut guard) = shared.lock()
                    {
                        *guard = Some(ClockSample {
                            secs,
                            at: Instant::now(),
                        });
                    }
                    line.clear();
                }
            } else if line.len() < 256 {
                line.push(byte);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::path::Path;

    fn stereo(path: &Path, samples: &str) {
        assert!(
            Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("aevalsrc={samples}:s=48000"))
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn atempo_chain_stays_within_safe_filter_bounds() {
        assert_eq!(atempo_chain(1.0), None);
        assert_eq!(atempo_chain(0.5).as_deref(), Some("atempo=0.500000"));
        assert_eq!(
            atempo_chain(0.25).as_deref(),
            Some("atempo=0.5,atempo=0.500000")
        );
        assert_eq!(atempo_chain(2.0).as_deref(), Some("atempo=2.000000"));
        assert_eq!(
            atempo_chain(4.0).as_deref(),
            Some("atempo=2,atempo=2.000000")
        );
        assert_eq!(
            atempo_chain(0.3).as_deref(),
            Some("atempo=0.5,atempo=0.600000")
        );
    }

    #[test]
    fn parses_ffplay_status_lines_and_ignores_noise() {
        assert_eq!(
            parse_ffplay_clock_line("   nan    :  0.000 fd=   0 aq=    0KB"),
            None
        );
        assert_eq!(
            parse_ffplay_clock_line("\x1b[2K  -0.04 M-A: -0.000 fd=   0 aq=    0KB"),
            Some(-0.04)
        );
        assert_eq!(
            parse_ffplay_clock_line("   1.27 M-A:  0.000 fd=   0 aq=   12KB"),
            Some(1.27)
        );
        assert_eq!(
            parse_ffplay_clock_line("  12.50 A-V:  0.002 fd=   0 aq=   12KB"),
            Some(12.50)
        );
        assert_eq!(
            parse_ffplay_clock_line("42 something unexpected happened"),
            None
        );
    }

    #[test]
    fn audio_clock_holds_startup_corrects_drift_monotonically_and_falls_back() {
        let ms = Duration::from_millis;
        let t0 = Instant::now();

        // 1. Startup hold: waits up to STARTUP_HOLD before advancing when no sample has arrived.
        let mut clock = AudioClock::new(t0);
        assert_eq!(clock.advance(t0 + ms(80), None, false), Duration::ZERO);
        assert_eq!(clock.advance(t0 + ms(200), None, false), Duration::ZERO);
        assert!(clock.status().is_none());

        // 2. Fallback to wall clock once STARTUP_HOLD expires without any sink report.
        assert_eq!(clock.advance(t0 + ms(280), None, false), ms(80));
        assert_eq!(clock.advance(t0 + ms(320), None, false), ms(40));

        // 3. Real startup latency + negative hardware prefill holds at 0 until sample 0 plays.
        let mut clock = AudioClock::new(t0);
        let prefill = ClockSample {
            secs: -0.04,
            at: t0 + ms(100),
        };
        assert_eq!(
            clock.advance(t0 + ms(100), Some(prefill), false),
            Duration::ZERO
        );
        assert_eq!(clock.status().unwrap().playhead(), Duration::ZERO);
        assert_eq!(clock.status().unwrap().offset_ms(), -140);
        // Still before 140 ms latency mark -> stays at 0.
        assert_eq!(
            clock.advance(t0 + ms(130), Some(prefill), false),
            Duration::ZERO
        );
        // Past 140 ms mark -> begins advancing in lockstep with audio output.
        let step1 = clock.advance(
            t0 + ms(180),
            Some(ClockSample {
                secs: 0.04,
                at: t0 + ms(180),
            }),
            false,
        );
        assert!(step1 >= ms(30) && step1 <= ms(50), "step1={step1:?}");
        assert!(clock.status().unwrap().drift_ms().abs() <= 15);

        // 4. Clock ahead of audio (e.g. hardware underrun) holds or slews down, NEVER jumps backwards.
        let before = clock.synced_out;
        let xrun = ClockSample {
            secs: -0.06, // sudden 150ms underrun? Actually shift offset by -120ms from current
            at: t0 + ms(220),
        };
        let _ = xrun;
        // Inject a 120ms lag relative to current expected output (expected 0.08 at t=220 -> report -0.04? wait: use t=500)
        let normal = ClockSample {
            secs: 0.36,
            at: t0 + ms(500),
        };
        let _ = clock.advance(t0 + ms(500), Some(normal), false);
        assert!(clock.synced_out >= before);
        // Simulate a 300ms audio pause (xrun): wall is 800ms, audio is still at 0.36s.
        let lagged = ClockSample {
            secs: 0.36,
            at: t0 + ms(800),
        };
        let prev_synced = clock.synced_out;
        let step_lag = clock.advance(t0 + ms(800), Some(lagged), false);
        // Must hold (zero advance) while waiting for audio, never move backwards.
        assert_eq!(step_lag, Duration::ZERO);
        assert_eq!(clock.synced_out, prev_synced);

        // 5. Large caller stall (audio jumped far ahead) snaps forward to catch up.
        let jumped = ClockSample {
            secs: 1.50,
            at: t0 + ms(1940),
        };
        let snap_step = clock.advance(t0 + ms(1940), Some(jumped), false);
        assert!(
            snap_step > ms(900),
            "expected catch-up snap, got {snap_step:?}"
        );
        assert!(clock.status().unwrap().drift_ms().abs() <= 15);
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn mixes_real_stereo_tracks_with_independent_gain_master_gain_and_seek() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("left.wav");
        let extra = dir.path().join("right.wav");
        stereo(&primary, "0.5|0:d=1");
        stereo(&extra, "0|0.5*gte(t\\,0.5):d=1");
        let source = Source::probe(&primary).unwrap();
        assert!(source.audio && !source.video);
        let mix = AudioMix::new(50).track(extra, 25).volume(50);
        let mut command = mix
            .command(&source, Duration::from_millis(600), None, 1.0)
            .unwrap()
            .unwrap();
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let wav = output.stdout;
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let samples = &wav[start..];
        assert_eq!(samples.len(), 48000 * 4 * 4 / 10);
        let left = i16::from_le_bytes([samples[0], samples[1]]);
        let right = i16::from_le_bytes([samples[2], samples[3]]);
        assert!((left - 4096).abs() <= 1, "{left}");
        assert!((right - 2048).abs() <= 1, "{right}");
        assert!(
            mix.volume(0)
                .command(&source, Duration::ZERO, None, 1.0)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn mixes_at_adjustable_playback_speeds_including_buffered_loops() {
        let dir = tempfile::tempdir().unwrap();
        let tone = dir.path().join("tone.wav");
        stereo(&tone, "0.5*sin(2*PI*440*t)|0.25*sin(2*PI*880*t):d=1");
        let source = Source::probe(&tone).unwrap();
        let mix = AudioMix::new(100);

        for (speed, expected_bytes) in [
            (0.5, 48_000 * 4 * 2),
            (2.0, 48_000 * 4 / 2),
            (4.0, 48_000 * 4 / 4),
        ] {
            let mut command = mix
                .command(&source, Duration::ZERO, None, speed)
                .unwrap()
                .unwrap();
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "speed={speed}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let wav = output.stdout;
            let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
            let pcm_len = wav.len() - start;
            assert!(
                pcm_len.abs_diff(expected_bytes) <= 48_000 * 4 / 100,
                "speed={speed}: got {pcm_len}, expected ~{expected_bytes}"
            );
            // Verify actual non-silent audio signal is present.
            let peak = wav[start..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[lo, hi]| i16::from_le_bytes([lo, hi]).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!(
                peak > 8_000,
                "speed={speed}: expected audible signal, peak={peak}"
            );
        }

        // Buffered loop at 2.0x streams seamlessly past multiple passes.
        let region = Duration::from_millis(200)..Duration::from_millis(600);
        let mut command = mix
            .command(&source, Duration::from_millis(300), Some(&region), 2.0)
            .unwrap()
            .unwrap();
        let mut mixer = Process::spawn("ffmpeg", &mut command).unwrap();
        let mut output = mixer.0.stdout.take().unwrap();
        let mut wav = vec![0u8; 48_000 * 4]; // 1 full output second = 5 passes at 2.0x
        output.read_exact(&mut wav).unwrap();
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let peak = wav[start..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| i16::from_le_bytes([lo, hi]).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 8_000, "buffered 2x loop peak={peak}");
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn repeats_a_region_sample_for_sample_on_every_track() {
        let dir = tempfile::tempdir().unwrap();
        let ramp = dir.path().join("ramp.wav");
        let short = dir.path().join("short.wav");
        // The left level identifies the time. The right track ends mid-region.
        stereo(&ramp, "0.5*t|0:d=1");
        stereo(&short, "0|0.25:d=0.4");
        let source = Source::probe(&ramp).unwrap();
        let mix = AudioMix::new(100).track(short, 100);
        let ms = Duration::from_millis;
        let region = ms(250)..ms(650);
        let mut command = mix
            .command(&source, ms(500), Some(&region), 1.0)
            .unwrap()
            .unwrap();
        let mut mixer = Process::spawn("ffmpeg", &mut command).unwrap();
        let mut output = mixer.0.stdout.take().unwrap();
        let mut wav = vec![0; 48_000 * 4 * 2];
        output.read_exact(&mut wav).unwrap();
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut time = 24_000;
        for sample in wav[start..].as_chunks::<4>().0 {
            let left = i32::from(i16::from_le_bytes([sample[0], sample[1]]));
            let right = i32::from(i16::from_le_bytes([sample[2], sample[3]]));
            let expected = if time < 19_200 { 8192 } else { 0 };
            assert!((left - time * 16_384 / 48_000).abs() <= 1, "{time}: {left}");
            assert!((right - expected).abs() <= 1, "{time}: {right}");
            time += 1;
            if time == 31_200 {
                time = 12_000;
            }
        }
        // A lead-in plays once, up to the end of the region and no further.
        let mut command = mix
            .command(&source, ms(100), Some(&region), 1.0)
            .unwrap()
            .unwrap();
        let wav = command.output().unwrap().stdout;
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        assert_eq!(wav.len() - start, 48 * 550 * 4);
    }

    #[test]
    fn extract_waveform_returns_none_immediately_when_precancelled() {
        // Nonexistent path would fail if probed or spawned; precancellation exits before I/O.
        let result = Waveform::extract_cancellable(
            Path::new("/nonexistent/should-not-open.wav"),
            64,
            || true,
        )
        .unwrap();
        assert!(result.is_none());
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn extracts_waveform_peaks_matching_generated_signal_envelope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("envelope.wav");
        // 0.0-0.5s silent, 0.5-1.0s 25% sine, 1.0-1.5s 90% sine, 1.5-2.0s silent.
        stereo(
            &path,
            "(0.25*between(t\\,0.5\\,1.0)+0.9*between(t\\,1.0\\,1.5))*sin(2*PI*440*t)|0:d=2",
        );
        let wave = Waveform::extract(&path, 40).unwrap();
        assert_eq!(wave.len(), 40);
        let peaks = wave.peaks();
        // Segment 0 (bins 1..9): silence
        assert!(peaks[1..9].iter().all(|&p| p < 0.02), "{:?}", &peaks[1..9]);
        // Segment 1 (bins 11..19): ~0.25
        let seg1_max = peaks[11..19].iter().copied().fold(0.0f32, f32::max);
        assert!((0.10..=0.35).contains(&seg1_max), "seg1_max={seg1_max}");
        // Segment 2 (bins 21..29): ~0.90 (mono downmix of L=0.9, R=0 is ~0.45)
        let seg2_max = peaks[21..29].iter().copied().fold(0.0f32, f32::max);
        assert!(
            seg2_max > seg1_max * 2.5,
            "seg1={seg1_max}, seg2={seg2_max}"
        );
        // Segment 3 (bins 31..39): silence
        assert!(
            peaks[31..39].iter().all(|&p| p < 0.02),
            "{:?}",
            &peaks[31..39]
        );
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn cancels_waveform_extraction_mid_stream_and_reaps_ffmpeg() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        // 12 s @ 8 kHz mono s16le is ~192 KB (~12 read chunks of 16 KB).
        stereo(&path, "0.5*sin(2*PI*440*t)|0:d=12");

        let checks = AtomicUsize::new(0);
        // Checks: 1 before probe, 1 after probe, 1 before spawn, then 1 per loop chunk.
        // Cancel on the 2nd chunk inside the streaming loop (check #5) while most of the
        // file remains unread so Process::drop kills and reaps ffmpeg mid-stream.
        let result = Waveform::extract_cancellable(&path, 240, || {
            checks.fetch_add(1, Ordering::Relaxed) >= 4
        })
        .unwrap();
        assert!(result.is_none(), "expected mid-stream cancellation");
        assert_eq!(checks.load(Ordering::Relaxed), 5);
    }
}
