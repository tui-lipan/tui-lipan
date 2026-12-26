use std::ops::Range;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::{MediaError, Process, Result, Source, ffmpeg, input, local};

// Repeating inside the mixer avoids a gap, but holds the region in memory.
// A minute of float stereo is about 23 MB. Longer regions restart the mix.
const MAX_BUFFERED: Duration = Duration::from_secs(60);

/// Whether one mixer process can repeat the region from this position.
fn can_buffer(region: &Range<Duration>, position: Duration) -> bool {
    region.contains(&position) && region.end - region.start <= MAX_BUFFERED
}

/// Nearest 48 kHz sample.
fn samples(time: Duration) -> u128 {
    (time.as_nanos() * 48_000 + 500_000_000) / 1_000_000_000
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

    /// Mix from `position` to the end of the file or the region ahead.
    /// A region that fits in memory repeats until the process is stopped.
    fn command(
        &self,
        source: &Source,
        position: Duration,
        region: Option<&Range<Duration>>,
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
            // Buffer the whole region even when starting partway through it.
            let size = samples(region.end - region.start);
            let skip = samples(position - region.start);
            graph.push_str(&format!(
                ",aresample=48000,atrim=end_sample={size},aloop=loop=-1:size={size},\
                 atrim=start_sample={skip},asetpts=N/SR/TB"
            ));
        }
        graph.push_str("[out]");
        command
            .args(["-filter_complex_threads", "1", "-filter_complex"])
            .arg(graph)
            .args(["-map", "[out]"]);
        if buffered.is_none() {
            let end = region.map_or(source.duration, |r| r.end);
            command
                .arg("-t")
                .arg(format!("{:.6}", end.saturating_sub(position).as_secs_f64()));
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
}

impl Audio {
    pub(super) fn start(
        mix: &AudioMix,
        source: &Source,
        position: Duration,
        region: Option<&Range<Duration>>,
    ) -> Result<Option<Self>> {
        let Some(mut command) = mix.command(source, position, region)? else {
            return Ok(None);
        };
        let mut mixer = Process::spawn("ffmpeg", &mut command)?;
        let pipe = mixer.0.stdout.take().ok_or(MediaError::Decode("audio"))?;
        let mut sink = Command::new("ffplay");
        sink.args([
            "-v",
            "error",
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
        .stdout(Stdio::null());
        let sink = Process::spawn("ffplay", &mut sink)?;
        Ok(Some(Self {
            mixer,
            sink,
            repeats: region.is_some_and(|r| can_buffer(r, position)),
        }))
    }

    /// Whether the mix repeats its region without a restart.
    pub(super) fn repeats(&self) -> bool {
        self.repeats
    }

    pub(super) fn check(&mut self) -> Result<()> {
        let mixer = self.mixer.0.try_wait()?;
        if mixer.is_some_and(|s| !s.success()) {
            return Err(MediaError::Decode("audio"));
        }
        if let Some(status) = self.sink.0.try_wait()?
            && (!status.success() || mixer.is_none())
        {
            return Err(MediaError::Output);
        }
        Ok(())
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
            .command(&source, Duration::from_millis(600), None)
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
                .command(&source, Duration::ZERO, None)
                .unwrap()
                .is_none()
        );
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
            .command(&source, ms(500), Some(&region))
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
            .command(&source, ms(100), Some(&region))
            .unwrap()
            .unwrap();
        let wav = command.output().unwrap().stdout;
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        assert_eq!(wav.len() - start, 48 * 550 * 4);
    }
}
