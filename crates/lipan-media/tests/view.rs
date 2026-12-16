use lipan_media::{FrameError, VideoFrame, VideoView};
use tui_lipan::host::{PixelSize, PresentOutcome};
use tui_lipan::prelude::*;
use tui_lipan::{AutomationId, AutomationOptions, AutomationSession, SemanticRole, TestBackend};

struct Picture(VideoView);

impl Component for Picture {
    type Properties = ();
    type State = ();
    type Message = VideoView;

    fn create_state(&self, _: &()) {}
    fn update(&mut self, view: VideoView, _: &mut Context<Self>) -> Update {
        self.0 = view;
        Update::render()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone().automation_id("clip")
    }
}

#[test]
fn rejects_empty_or_incomplete_scanlines() {
    for (width, height, len) in [(0, 1, 0), (1, 2, 5), (1, 1, 4), (65535, 65535, 1)] {
        assert!(matches!(
            VideoFrame::from_rgb(width, height, vec![0; len]),
            Err(FrameError::InvalidSize { .. })
        ));
    }
}

#[test]
fn cell_fallback_preserves_rows_and_letterboxes_after_replacement() {
    let mut ui = TestBackend::new(Picture(VideoView::new(None).alt("Waiting")));
    ui.render();
    assert!(ui.capture_frame().plain_text().contains("Waiting"));
    let frame = VideoFrame::from_rgb(1, 2, [255, 0, 0, 0, 0, 255]).unwrap();
    ui.dispatch(VideoView::new(Some(&frame)).size(3, 1).cells(true))
        .unwrap();
    ui.render();
    let shot = ui.capture_frame();
    assert_eq!(shot.cell(0, 0).fg, Color::rgb(0, 0, 0));
    assert_eq!(shot.cell(1, 0).symbol, "▀");
    assert_eq!(shot.cell(1, 0).fg, Color::rgb(255, 0, 0));
    assert_eq!(shot.cell(1, 0).bg, Color::rgb(0, 0, 255));
    assert_eq!(shot.cell(2, 0).bg, Color::rgb(0, 0, 0));
    assert!(shot.images.is_empty());
}

#[test]
fn image_and_placeholder_keep_the_authored_accessible_name_and_id() {
    let frame = VideoFrame::from_rgb(1, 1, [1, 2, 3]).unwrap();
    for view in [
        VideoView::new(None),
        VideoView::new(Some(&frame)),
        VideoView::new(Some(&frame)).cells(true),
    ] {
        let session = AutomationSession::new(
            Picture(view.size(3, 1).alt("海辺")),
            AutomationOptions::default().viewport(3, 1),
        )
        .unwrap();
        let image = session
            .snapshot()
            .semantics
            .nodes()
            .find(|n| n.role == SemanticRole::Image)
            .unwrap();
        assert_eq!(image.name.as_deref(), Some("海辺"));
        assert_eq!(image.automation_id, Some(AutomationId::new("clip")));
    }
}

#[test]
fn hosted_image_and_capture_replace_pixels_at_constant_geometry() {
    let mut ui = TestBackend::new(Picture(VideoView::new(None)));
    for rgb in [[220, 0, 0], [0, 30, 200]] {
        let frame = VideoFrame::from_rgb(2, 2, rgb.repeat(4)).unwrap();
        ui.dispatch(VideoView::new(Some(&frame)).size(6, 3))
            .unwrap();
        ui.render();
        let shot = ui.capture_frame();
        assert!(shot.plain_text().contains('▀'));
        assert_eq!(&shot.images[0].rgba[..3], &rgb);
        assert!(ui.present(
            PixelSize {
                width: 8,
                height: 16
            },
            |presentation| {
                let images = &presentation.surfaces[0].images;
                let source = images.source(images.placements()[0].source).unwrap();
                assert_eq!(&source.pixels().unwrap().data()[..3], &rgb);
                PresentOutcome::Presented
            }
        ));
    }
}
