//! A portable frame display without any FFmpeg programs or media files.
use lipan_media::{VideoFrame, VideoView};
use tui_lipan::prelude::*;

struct Picture(VideoFrame);

impl Component for Picture {
    type Properties = ();
    type State = ();
    type Message = ();

    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let area = ctx.viewport();
        VideoView::new(Some(&self.0))
            .size(area.w, area.h)
            .alt("Gradient from midnight blue to coral")
            .cells(true)
            .into()
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let rgb: Vec<_> = (0..100u8)
        .flat_map(|y| {
            (0..160u8).flat_map(move |x| {
                let level = x / 2 + y;
                [20 + level, 26 + level / 2, 94 + x / 3]
            })
        })
        .collect();
    App::new()
        .mount(Picture(VideoFrame::from_rgb(160, 100, rgb)?))
        .run()?;
    Ok(())
}
