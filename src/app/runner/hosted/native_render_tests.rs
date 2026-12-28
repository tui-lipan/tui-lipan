use super::HostedApp;
use crate::automation::ClockMode;
use crate::host::{Damage, HostProfile, NativePrimitive, PixelSize, PresentOutcome, Wait};
use crate::prelude::*;

#[derive(Default)]
struct Settings {
    custom_track: bool,
    dialog: bool,
}

impl Component for Settings {
    type Properties = ();
    type State = f64;
    type Message = ();

    fn create_state(&self, _: &()) -> f64 {
        0.0
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('c') => self.custom_track = true,
            _ => ctx.state += 0.25,
        }
        KeyUpdate::handled(Update::render())
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut slider = Slider::new(ctx.state).show_value(false);
        if self.custom_track {
            slider = slider.filled_track_symbol("=");
        }
        let mut content = VStack::new()
            .child(Text::new("Playback speed"))
            .child(slider);
        if self.dialog {
            content = content.child(
                Modal::new()
                    .width(Length::Px(24))
                    .child(Text::new("Save settings?")),
            );
        }
        content.into()
    }
}

fn profile() -> HostProfile {
    let mut profile = HostProfile::new(
        41,
        10,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = ClockMode::Controlled;
    profile.max_surfaces = 4;
    profile
}

#[test]
fn fractional_slider_motion_survives_a_busy_host_without_changing_cells() {
    fn slider_cells(frame: &crate::host::PresentationFrame<'_>) -> String {
        frame.surfaces[0].cells.row(1).map(|c| c.symbol()).collect()
    }

    fn thumb_x(ops: &[NativePrimitive]) -> f32 {
        ops.iter()
            .find_map(|op| match op {
                NativePrimitive::Box {
                    rect,
                    stroke: Some(_),
                    ..
                } => Some(rect.x),
                _ => None,
            })
            .expect("slider thumb")
    }

    let mut options = profile();
    let host = |opts| HostedApp::new(App::new(), Settings::default(), (), opts, ()).unwrap();
    let mut grid = host(options);
    let fallback = grid.frame().unwrap().unwrap();
    assert!(fallback.surfaces[0].primitives.is_empty());
    let cells = slider_cells(&fallback);
    assert!(cells.contains('●'));

    options.native_rendering = true;
    let mut desktop = host(options);
    let initial = desktop.frame().unwrap().unwrap();
    assert_eq!(slider_cells(&initial), cells);
    let before = thumb_x(initial.surfaces[0].primitives);
    let generation = initial.generation;
    desktop.presented(generation, PresentOutcome::Presented);

    // A one-pixel motion on a 40-cell track leaves the terminal thumb in place.
    desktop.dispatch(super::tests::key('+'));
    assert_eq!(desktop.advance().unwrap(), Wait::Now);
    let moved = desktop.frame().unwrap().expect("pixel-only damage");
    assert_eq!(slider_cells(&moved), cells);
    assert_eq!(moved.surfaces[0].damage, Damage::Full);
    let after = moved.surfaces[0].primitives.to_vec();
    assert!(thumb_x(&after) > before);
    let generation = moved.generation;
    desktop.presented(generation, PresentOutcome::NotPresented);

    let retry = desktop.frame().unwrap().expect("unpresented pixel change");
    assert_eq!(retry.surfaces[0].damage, Damage::Full);
    assert_eq!(retry.surfaces[0].primitives, after);
    let generation = retry.generation;
    desktop.presented(generation, PresentOutcome::Presented);
    assert!(desktop.frame().unwrap().is_none());

    // The filled section is still empty. A custom track opts out of pixel
    // drawing without changing a single glyph. The host must show the grid again.
    desktop.dispatch(super::tests::key('c'));
    desktop.advance().unwrap();
    let restored = desktop.frame().unwrap().expect("removed pixel controls");
    assert_eq!(slider_cells(&restored), cells);
    assert_eq!(restored.surfaces[0].damage, Damage::Full);
    assert!(
        !restored.surfaces[0]
            .primitives
            .iter()
            .any(|op| matches!(op, NativePrimitive::Box { .. }))
    );
}

#[test]
fn standalone_and_native_pane_share_the_same_overlay_paint() {
    let mut profile = profile();
    profile.native_rendering = true;
    let mut app = HostedApp::new(
        App::new(),
        Settings {
            dialog: true,
            ..Settings::default()
        },
        (),
        profile,
        (),
    )
    .unwrap();
    let frame = app.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces.len(), 2);
    for (surface, label) in frame
        .surfaces
        .iter()
        .zip(["Playback speed", "Save settings?"])
    {
        assert!(
            surface.primitives.iter().any(|op| matches!(op,
                NativePrimitive::Text { text, .. } if text == label
            )),
            "missing shaped label {label} on its own surface"
        );
    }

    #[cfg(all(unix, feature = "native-pane"))]
    {
        use super::HostScreen;
        use crate::app::presentation::Presentation;
        use crate::host::PaneFrame;

        // Compare both real paths on the same reconciled tree. The pane format
        // includes every layer's cells, geometry and operations, independent of
        // a particular host's generation, damage history or surface IDs.
        let mut direct = Vec::new();
        PaneFrame::capture(&frame)
            .unwrap()
            .write_to(&mut direct)
            .unwrap();
        let mut screen = HostScreen::new(
            profile.columns,
            profile.rows,
            profile.cell_size,
            profile.max_surfaces,
        );
        let mut pane = Vec::new();
        app.runner
            .capture_native_pane(&mut screen, &mut Presentation::default())
            .unwrap()
            .unwrap()
            .write_to(&mut pane)
            .unwrap();
        assert!(direct == pane, "standalone and pane paints diverged");
    }
}
