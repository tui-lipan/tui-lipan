use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::{MediaError, Process, Result, Source, ffmpeg, input, local};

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

    fn command(&self, source: &Source, position: Duration) -> Result<Option<Command>> {
        if self.volume == 0 {
            return Ok(None);
        }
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
            input(&mut command, &local(path)?, position);
            filter.push_str(&format!("[{count}:a:0]volume={gain}/100[a{count}];"));
            labels.push_str(&format!("[a{count}]"));
            count += 1;
        }
        if count == 0 {
            return Ok(None);
        }
        let graph = format!(
            "{filter}{labels}amix=inputs={count}:normalize=0:duration=longest,volume={}/100,apad[out]",
            self.volume
        );
        command
            .args(["-filter_complex_threads", "1", "-filter_complex"])
            .arg(graph)
            .args(["-map", "[out]", "-t"])
            .arg(format!(
                "{:.6}",
                source.duration.saturating_sub(position).as_secs_f64()
            ))
            .args([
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
}

impl Audio {
    pub(super) fn start(
        mix: &AudioMix,
        source: &Source,
        position: Duration,
    ) -> Result<Option<Self>> {
        let Some(mut command) = mix.command(source, position)? else {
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
        Ok(Some(Self { mixer, sink }))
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
    use std::path::Path;

    fn stereo(path: &Path, samples: &str) {
        assert!(
            Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("aevalsrc={samples}:s=48000:d=1"))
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
        stereo(&primary, "0.5|0");
        stereo(&extra, "0|0.5*gte(t\\,0.5)");
        let source = Source::probe(&primary).unwrap();
        assert!(source.audio && !source.video);
        let mix = AudioMix::new(50).track(extra, 25).volume(50);
        let mut command = mix
            .command(&source, Duration::from_millis(600))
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
                .command(&source, Duration::ZERO)
                .unwrap()
                .is_none()
        );
    }
}
