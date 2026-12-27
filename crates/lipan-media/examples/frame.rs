//! A portable frame and interactive waveform timeline display without FFmpeg or media files.
use std::time::Duration;

use lipan_media::{TimelineView, VideoFrame, VideoView, Waveform};
use tui_lipan::prelude::*;

const DURATION: Duration = Duration::from_secs(20);

struct Demo {
    position: Duration,
    frame: VideoFrame,
    waveform: Waveform,
}

impl Demo {
    fn new() -> std::result::Result<Self, lipan_media::FrameError> {
        let position = Duration::from_secs(4);
        let peaks = (0..120).map(|i| {
            let t = i as f32 / 120.0;
            let wave = (t * std::f32::consts::TAU * 5.0).sin().abs();
            let env = 0.25 + 0.75 * (t * std::f32::consts::PI).sin().max(0.0);
            wave * env
        });
        Ok(Self {
            position,
            frame: render_gradient(position)?,
            waveform: Waveform::from_peaks(peaks),
        })
    }
}

fn render_gradient(position: Duration) -> std::result::Result<VideoFrame, lipan_media::FrameError> {
    let shift = ((position.as_secs_f64() / DURATION.as_secs_f64()) * 80.0).round() as u8;
    let rgb: Vec<_> = (0..100u8)
        .flat_map(|y| {
            (0..160u8).flat_map(move |x| {
                let level = x / 2 + y;
                [
                    20u8.saturating_add(level),
                    26u8.saturating_add(level / 2),
                    94u8.saturating_add((x.wrapping_add(shift)) / 3),
                ]
            })
        })
        .collect();
    VideoFrame::from_rgb(160, 100, rgb)
}

impl Component for Demo {
    type Properties = ();
    type State = ();
    type Message = Duration;

    fn create_state(&self, _: &()) {}

    fn update(&mut self, position: Duration, _: &mut Context<Self>) -> Update {
        self.position = position.min(DURATION);
        if let Ok(frame) = render_gradient(self.position) {
            self.frame = frame;
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            KeyCode::Left => {
                self.position = self.position.saturating_sub(Duration::from_secs(1));
                if let Ok(frame) = render_gradient(self.position) {
                    self.frame = frame;
                }
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Right => {
                self.position = (self.position + Duration::from_secs(1)).min(DURATION);
                if let Ok(frame) = render_gradient(self.position) {
                    self.frame = frame;
                }
                KeyUpdate::handled(Update::render())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let area = ctx.viewport();
        let timeline_rows = if area.h >= 8 { 3 } else { 1 };
        let video_rows = area.h.saturating_sub(timeline_rows + 1).max(1);
        VStack::new()
            .child(
                VideoView::new(Some(&self.frame))
                    .size(area.w, video_rows)
                    .alt("Gradient from midnight blue to coral")
                    .cells(true),
            )
            .child(
                TimelineView::new(self.position, DURATION)
                    .waveform(Some(&self.waveform))
                    .loop_region(Some(Duration::from_secs(6)..Duration::from_secs(14)))
                    .size(area.w, timeline_rows)
                    .label("Synthetic waveform timeline")
                    .step(Duration::from_secs(1))
                    .on_seek(ctx.link().callback(|pos| pos))
                    .on_scrub(ctx.link().callback(|pos| pos)),
            )
            .child(Text::new(format!(
                "{:02}.{:01}s / {:02}s • Click/drag waveform or ←/→ to scrub • Q quit",
                self.position.as_secs(),
                self.position.subsec_millis() / 100,
                DURATION.as_secs()
            )))
            .into()
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    App::new().mount(Demo::new()?).run()?;
    Ok(())
}
