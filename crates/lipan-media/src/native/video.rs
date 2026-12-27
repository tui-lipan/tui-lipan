use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use super::{MediaError, Process, Result, Source, VideoFrame, ffmpeg, input};

const FPS: u32 = 24;
const MIN_DECODE_FPS: f64 = 6.0;
const DECODE: MediaError = MediaError::Decode("video");

/// Media frame rate decoded for a given playback speed.
///
/// At `1.0x` and slower, decode stays at 24 media fps for smooth slow motion.
/// Above `1.0x`, media fps scales down (`24 / speed`, floor 6 fps) so wall-time
/// decode and PNG work stays capped at 24 frames per second.
fn decode_fps(speed: f64, preview: bool) -> f64 {
    if preview || speed <= 1.0 {
        f64::from(FPS)
    } else {
        (f64::from(FPS) / speed).clamp(MIN_DECODE_FPS, f64::from(FPS))
    }
}

pub(super) struct Video {
    process: Process,
    frames: Receiver<Result<VideoFrame>>,
    offset: Duration,
    fps: f64,
    count: u64,
}

impl Video {
    pub(super) fn start(
        source: &Source,
        position: Duration,
        preview: bool,
        speed: f64,
    ) -> Result<Option<Self>> {
        if !source.video {
            return Ok(None);
        }
        let fps = decode_fps(speed, preview);
        let default_rate = fps == f64::from(FPS);
        let frame_step = if default_rate {
            Duration::from_secs(1) / FPS
        } else {
            Duration::from_secs_f64(1.0 / fps)
        };
        let offset = position.min(source.duration.saturating_sub(frame_step));
        // Start slightly earlier so seeking between low-rate frames retains
        // the picture that covers the target, including the final frame.
        let skip = (offset.min(Duration::from_secs(1)).as_secs_f64() * fps).floor() as u32;
        let seek = if default_rate {
            offset - Duration::from_secs(u64::from(skip)) / FPS
        } else {
            offset.saturating_sub(Duration::from_secs_f64(f64::from(skip) / fps))
        };
        let mut command = ffmpeg();
        input(&mut command, &source.path, seek);
        let fps_expr = if default_rate {
            format!("{FPS}")
        } else {
            format!("{fps:.6}")
        };
        command.args(["-map", "0:V:0", "-vf"]).arg(format!(
            "fps={fps_expr}:start_time=0:round=up:eof_action=pass,trim=start_frame={skip},scale=w='min(iw,640)':h='min(ih,360)':force_original_aspect_ratio=decrease"
        ));
        if preview {
            command.args(["-frames:v", "1"]);
        }
        command.args([
            "-threads",
            "1",
            "-vcodec",
            "ppm",
            "-f",
            "image2pipe",
            "pipe:1",
        ]);
        let mut process = Process::spawn("ffmpeg", &mut command)?;
        let mut reader = BufReader::new(process.0.stdout.take().ok_or(DECODE)?);
        // Each seek owns a fresh bounded queue. Dropping the old receiver
        // frees a blocked sender, and killing the process frees a blocked read.
        let (sender, frames) = mpsc::sync_channel(2);
        thread::Builder::new()
            .name("lipan-video".into())
            .spawn(move || {
                loop {
                    match read_frame(&mut reader) {
                        Ok(Some(frame)) => {
                            if sender.send(Ok(frame)).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            let _ = sender.send(Err(error));
                            break;
                        }
                    }
                }
            })?;
        Ok(Some(Self {
            process,
            frames,
            offset,
            fps,
            count: 0,
        }))
    }

    pub(super) fn matches_speed(&self, speed: f64) -> bool {
        (self.fps - decode_fps(speed, false)).abs() < 1e-3
    }

    /// True when the stream is exhausted. Never consume a future picture.
    pub(super) fn poll(
        &mut self,
        position: Duration,
        frame: &mut Option<VideoFrame>,
    ) -> Result<bool> {
        let elapsed = position.saturating_sub(self.offset);
        let due = if self.fps == f64::from(FPS) {
            elapsed.as_nanos() * u128::from(FPS) / 1_000_000_000
        } else {
            (elapsed.as_secs_f64() * self.fps).floor().max(0.0) as u128
        };
        while u128::from(self.count) <= due {
            match self.frames.try_recv() {
                Ok(result) => {
                    *frame = Some(result?);
                    self.count += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let Some(exit) = self.process.0.try_wait()? else {
                        break;
                    };
                    if !exit.success() || self.count == 0 {
                        return Err(DECODE);
                    }
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

// Parse the fixed P6 header emitted by FFmpeg. Frame boundaries depend on
// dimensions, never on a delimiter that could also be present in pixel data.
fn read_frame(reader: &mut impl BufRead) -> Result<Option<VideoFrame>> {
    let mut magic = [0; 3];
    if reader.fill_buf()?.is_empty() {
        return Ok(None);
    }
    reader.read_exact(&mut magic)?;
    let mut size = String::new();
    reader.take(32).read_line(&mut size)?;
    let mut depth = [0; 4];
    reader.read_exact(&mut depth)?;
    if &magic != b"P6\n" || &depth != b"255\n" {
        return Err(DECODE);
    }
    let (width, height) = size.trim().split_once(' ').ok_or(DECODE)?;
    let w = width.parse::<u16>().map_err(|_| DECODE)?;
    let h = height.parse::<u16>().map_err(|_| DECODE)?;
    if !(1..=640).contains(&w) || !(1..=360).contains(&h) {
        return Err(DECODE);
    }
    let mut rgb = vec![0; usize::from(w) * usize::from(h) * 3];
    reader.read_exact(&mut rgb)?;
    Ok(Some(VideoFrame::from_rgb(w, h, rgb)?))
}
