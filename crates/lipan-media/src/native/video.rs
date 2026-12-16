use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use super::{MediaError, Process, Result, Source, VideoFrame, ffmpeg, input};

const FPS: u32 = 24;
const DECODE: MediaError = MediaError::Decode("video");

pub(super) struct Video {
    process: Process,
    frames: Receiver<Result<VideoFrame>>,
    offset: Duration,
    count: u64,
}

impl Video {
    pub(super) fn start(
        source: &Source,
        position: Duration,
        preview: bool,
    ) -> Result<Option<Self>> {
        if !source.video {
            return Ok(None);
        }
        let offset = position.min(source.duration.saturating_sub(Duration::from_secs(1) / FPS));
        // Start slightly earlier so seeking between low-rate frames retains
        // the picture that covers the target, including the final frame.
        let skip =
            (offset.min(Duration::from_secs(1)).as_secs_f64() * f64::from(FPS)).floor() as u32;
        let mut command = ffmpeg();
        input(
            &mut command,
            &source.path,
            offset - Duration::from_secs(u64::from(skip)) / FPS,
        );
        command.args(["-map", "0:V:0", "-vf"]).arg(format!(
            "fps={FPS}:start_time=0:round=up:eof_action=pass,trim=start_frame={skip},scale=w='min(iw,640)':h='min(ih,360)':force_original_aspect_ratio=decrease"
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
            count: 0,
        }))
    }

    /// True when the stream is exhausted. Never consume a future picture.
    pub(super) fn poll(
        &mut self,
        position: Duration,
        frame: &mut Option<VideoFrame>,
    ) -> Result<bool> {
        let due = position.saturating_sub(self.offset).as_nanos() * u128::from(FPS) / 1_000_000_000;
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
