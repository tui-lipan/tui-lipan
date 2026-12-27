use std::ops::Range;
use std::time::Duration;

use lipan_media::{FrameError, TimelineView, VideoFrame, VideoView, Waveform};
use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};
use tui_lipan::host::{PixelSize, PresentOutcome};
use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationId, AutomationOptions, AutomationSession, Rect, SemanticRole, TestBackend,
};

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

#[derive(Clone, Debug, PartialEq, Eq)]
enum TimelineMsg {
    Seek(Duration),
    Scrub(Duration),
    SetRegion(Option<Range<Duration>>),
}

struct TimelineHarness {
    position: Duration,
    scrub: Option<Duration>,
    duration: Duration,
    waveform: Option<Waveform>,
    region: Option<Range<Duration>>,
    width: u16,
    height: u16,
    separate_scrub: bool,
    seeks: Vec<Duration>,
    scrubs: Vec<Duration>,
    keys: Vec<KeyCode>,
}

impl TimelineHarness {
    fn new(duration: Duration) -> Self {
        Self {
            position: Duration::ZERO,
            scrub: None,
            duration,
            waveform: None,
            region: None,
            width: 11,
            height: 1,
            separate_scrub: true,
            seeks: Vec::new(),
            scrubs: Vec::new(),
            keys: Vec::new(),
        }
    }
}

impl Component for TimelineHarness {
    type Properties = ();
    type State = ();
    type Message = TimelineMsg;

    fn create_state(&self, _: &()) {}

    fn update(&mut self, msg: TimelineMsg, _: &mut Context<Self>) -> Update {
        match msg {
            TimelineMsg::Seek(pos) => {
                self.scrub = None;
                self.position = pos;
                self.seeks.push(pos);
            }
            TimelineMsg::Scrub(pos) => {
                self.scrub = Some(pos);
                self.scrubs.push(pos);
            }
            TimelineMsg::SetRegion(region) => {
                self.region = region;
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, _: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Tab {
            return KeyUpdate::unhandled(Update::none());
        }
        self.keys.push(key.code);
        KeyUpdate::handled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let shown = self.scrub.unwrap_or(self.position);
        let mut timeline = TimelineView::new(shown, self.duration)
            .waveform(self.waveform.as_ref())
            .loop_region(self.region.clone())
            .size(self.width, self.height)
            .label("Scrubber")
            .step(Duration::from_secs(2))
            .fine_step(Duration::from_millis(500))
            .on_seek(ctx.link().callback(TimelineMsg::Seek));
        if self.separate_scrub {
            timeline = timeline.on_scrub(ctx.link().callback(TimelineMsg::Scrub));
        }
        timeline.automation_id("timeline")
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
fn hosted_image_replaces_pixels_and_text_capture_uses_the_label() {
    let mut ui = TestBackend::new(Picture(VideoView::new(None)));
    for rgb in [[220, 0, 0], [0, 30, 200]] {
        let frame = VideoFrame::from_rgb(2, 2, rgb.repeat(4)).unwrap();
        ui.dispatch(VideoView::new(Some(&frame)).size(6, 3).alt("Stage"))
            .unwrap();
        ui.render();
        let shot = ui.capture_frame();
        assert!(shot.plain_text().contains("Stage"));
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

#[test]
fn waveform_sanitizes_peaks_folds_pcm_and_preserves_transients() {
    let wave = Waveform::from_peaks([-0.5, 0.25, f32::NAN, f32::INFINITY, 1.5]);
    assert_eq!(wave.peaks(), &[0.0, 0.25, 0.0, 0.0, 1.0]);

    // Interleaved stereo: frame 0 has L=0, R=16384 (0.5); frame 1 has L=-32768 (1.0), R=0.
    let pcm = Waveform::from_pcm_i16(&[0, 16_384, i16::MIN, 0], 2, 2);
    assert_eq!(pcm.len(), 2);
    assert!((pcm.peaks()[0] - 0.5).abs() < 1e-4);
    assert!((pcm.peaks()[1] - 1.0).abs() < 1e-4);
    assert!(Waveform::from_pcm_i16(&[], 2, 4).is_empty());
    assert!(Waveform::from_pcm_i16(&[1000, 1000], 0, 4).is_empty());
    assert!(Waveform::from_pcm_i16(&[1000, 1000], 2, 0).is_empty());

    // Downsampling keeps the maximum peak in each bucket rather than averaging it away.
    let spiky = Waveform::from_peaks([0.0, 0.0, 0.9, 0.0, 0.1, 0.2, 0.0, 0.0]);
    assert_eq!(spiky.resample(2), vec![0.9, 0.2]);
    // Upsampling fills all target buckets.
    assert_eq!(spiky.resample(16).len(), 16);
}

#[test]
fn timeline_view_renders_waveform_playhead_and_loop_region() {
    let mut harness = TimelineHarness::new(Duration::from_secs(10));
    harness.position = Duration::from_secs(5);
    harness.width = 11;
    harness.height = 3;
    harness.waveform = Some(Waveform::from_peaks([0.0, 0.2, 0.5, 1.0, 1.0, 0.5]));
    harness.region = Some(Duration::from_secs(6)..Duration::from_secs(9));

    let mut ui = TestBackend::new_with_viewport(
        harness,
        Rect {
            x: 0,
            y: 0,
            w: 11,
            h: 3,
        },
    );
    ui.render();
    let shot = ui.capture_frame();

    // Playhead at 5s / 10s lands on column 5 across all rows.
    for row in 0..3 {
        assert_eq!(shot.cell(5, row).symbol, "┃");
    }
    // Played waveform column uses Cyan, unplayed region column uses Yellow.
    assert_eq!(shot.cell(2, 2).fg, Color::Cyan);
    assert_eq!(shot.cell(7, 2).fg, Color::Yellow);
    // Peak column near 1.0 fills the top row too.
    assert_ne!(shot.cell(6, 0).symbol, " ");
}

#[test]
fn timeline_view_seeks_on_click_scrubs_on_drag_and_steps_with_keys() {
    let mut harness = TimelineHarness::new(Duration::from_secs(10));
    harness.width = 11;
    harness.height = 1;
    let mut ui = TestBackend::new_with_viewport(
        harness,
        Rect {
            x: 0,
            y: 0,
            w: 11,
            h: 1,
        },
    );
    ui.render();

    // 1. Click column 5 of 0..=10 -> seeks to 5.0 s and focuses the timeline.
    ui.send_mouse(MouseEvent {
        x: 5,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.send_mouse(MouseEvent {
        x: 5,
        y: 0,
        kind: MouseKind::Up(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.render();
    assert_eq!(ui.component().seeks, vec![Duration::from_secs(5)]);
    assert!(ui.component().scrubs.is_empty());

    // 2. Drag from column 5 -> 7 -> 9 previews via on_scrub only (zero seeks mid-drag),
    //    then commits once on release via on_seek.
    let seeks_before_drag = ui.component().seeks.len();
    ui.send_mouse(MouseEvent {
        x: 5,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.send_mouse(MouseEvent {
        x: 7,
        y: 0,
        kind: MouseKind::Drag(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.render();
    assert_eq!(ui.component().seeks.len(), seeks_before_drag);
    assert_eq!(ui.component().scrub, Some(Duration::from_secs(7)));
    assert_eq!(ui.capture_frame().cell(7, 0).symbol, "┃");

    ui.send_mouse(MouseEvent {
        x: 9,
        y: 0,
        kind: MouseKind::Drag(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.render();
    assert_eq!(ui.component().seeks.len(), seeks_before_drag);
    assert_eq!(ui.component().scrub, Some(Duration::from_secs(9)));
    assert_eq!(ui.capture_frame().cell(9, 0).symbol, "┃");

    ui.send_mouse(MouseEvent {
        x: 9,
        y: 0,
        kind: MouseKind::Up(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.render();
    assert!(
        ui.component().scrubs.contains(&Duration::from_secs(7))
            && ui.component().scrubs.contains(&Duration::from_secs(9)),
        "scrubs={:?}",
        ui.component().scrubs
    );
    assert_eq!(ui.component().seeks.len(), seeks_before_drag + 1);
    assert_eq!(ui.component().seeks.last(), Some(&Duration::from_secs(9)));
    assert_eq!(ui.component().scrub, None);

    // 3. Focused keyboard stepping (Right clamps at 10s, Shift+Left steps 500ms, Home -> 0s).
    ui.send_key(KeyEvent::new(KeyCode::Right, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::from_secs(10));

    ui.send_key(KeyEvent::new(KeyCode::Left, KeyMods::SHIFT))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::from_millis(9_500));

    ui.send_key(KeyEvent::new(KeyCode::Home, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::ZERO);

    ui.send_key(KeyEvent::new(KeyCode::End, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::from_secs(10));

    // Unrelated keys (like Space) pass through to the parent component.
    ui.send_key(KeyEvent::new(KeyCode::Char(' '), KeyMods::NONE))
        .unwrap();
    assert_eq!(ui.component().keys, vec![KeyCode::Char(' ')]);

    // 4. Without a separate on_scrub callback, dragging falls back to on_seek.
    let mut seek_only = TimelineHarness::new(Duration::from_secs(10));
    seek_only.separate_scrub = false;
    let mut ui = TestBackend::new_with_viewport(
        seek_only,
        Rect {
            x: 0,
            y: 0,
            w: 11,
            h: 1,
        },
    );
    ui.render();
    ui.send_mouse(MouseEvent {
        x: 1,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.send_mouse(MouseEvent {
        x: 4,
        y: 0,
        kind: MouseKind::Drag(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    ui.send_mouse(MouseEvent {
        x: 4,
        y: 0,
        kind: MouseKind::Up(MouseButton::Left),
        mods: KeyMods::NONE,
    })
    .unwrap();
    assert!(ui.component().seeks.contains(&Duration::from_secs(4)));
}

#[test]
fn timeline_view_focus_and_home_respect_loop_region() {
    let mut harness = TimelineHarness::new(Duration::from_secs(10));
    harness.position = Duration::from_secs(6);
    harness.region = Some(Duration::from_secs(3)..Duration::from_secs(7));
    let mut ui = TestBackend::new_with_viewport(
        harness,
        Rect {
            x: 0,
            y: 0,
            w: 11,
            h: 1,
        },
    );
    ui.render();

    // Unfocused: Home bubbles to the parent component rather than seeking the timeline.
    ui.send_key(KeyEvent::new(KeyCode::Home, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert!(ui.component().seeks.is_empty());
    assert_eq!(ui.component().keys, vec![KeyCode::Home]);

    // Focus via Tab, then Home seeks to the active A-B loop start (3s), not 0s,
    // without bubbling to the parent component.
    ui.send_key(KeyEvent::new(KeyCode::Tab, KeyMods::NONE))
        .unwrap();
    ui.send_key(KeyEvent::new(KeyCode::Home, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::from_secs(3));
    assert_eq!(ui.component().seeks, vec![Duration::from_secs(3)]);
    assert_eq!(ui.component().keys, vec![KeyCode::Home]);

    // Clearing the loop region makes Home seek to 0s.
    ui.dispatch(TimelineMsg::SetRegion(None)).unwrap();
    ui.render();
    ui.send_key(KeyEvent::new(KeyCode::Home, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::ZERO);
    assert_eq!(
        ui.component().seeks,
        vec![Duration::from_secs(3), Duration::ZERO]
    );

    // A degenerate (empty/reversed) region falls back to 0s.
    ui.dispatch(TimelineMsg::Seek(Duration::from_secs(5)))
        .unwrap();
    ui.dispatch(TimelineMsg::SetRegion(Some(
        Duration::from_secs(4)..Duration::from_secs(4),
    )))
    .unwrap();
    ui.render();
    ui.send_key(KeyEvent::new(KeyCode::Home, KeyMods::NONE))
        .unwrap();
    ui.render();
    assert_eq!(ui.component().position, Duration::ZERO);
}

#[test]
fn timeline_view_exposes_slider_semantics_and_automation_id() {
    let mut harness = TimelineHarness::new(Duration::from_secs(10));
    harness.position = Duration::from_secs(3);
    let session =
        AutomationSession::new(harness, AutomationOptions::default().viewport(11, 1)).unwrap();
    let slider = session
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.role == SemanticRole::Slider)
        .unwrap();
    assert_eq!(slider.name.as_deref(), Some("Scrubber"));
    assert_eq!(slider.automation_id, Some(AutomationId::new("timeline")));
}
