use super::HostedApp;
use crate::automation::ClockMode;
use crate::host::{
    Damage, HostProfile, NativePrimitive, NativeRect, PixelSize, PresentOutcome, Surface, Wait,
};
use crate::prelude::*;
use crate::style::OverlayChrome;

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
                    .title("Settings")
                    .chrome(OverlayChrome::soft())
                    .frame_style(Style::new().bg(Color::Rgb(24, 28, 38)))
                    .focus_style(Style::new().fg(Color::Rgb(240, 90, 110)))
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

fn assert_outer_border(surface: &Surface<'_>, cell: PixelSize) {
    let cw = cell.width as f32;
    let ch = cell.height as f32;
    let bounds = NativeRect::new(
        0.0,
        0.0,
        f32::from(surface.cells.width()) * cw,
        f32::from(surface.cells.height()) * ch,
    );
    assert!(surface.corner_radius > 0.0);
    let corner = surface.cells.cell(0, 0).unwrap();
    assert!(matches!(corner.symbol(), "┌" | "╭"));
    assert!(surface.primitives.iter().any(|op| matches!(op,
        NativePrimitive::Box { rect, radius, stroke: Some((color, width)), .. }
            if *rect == bounds && *radius == surface.corner_radius && *color == corner.fg() && *width > 0.0
    )), "the border must follow the surface and its resolved cell color");

    // Keep the terminal fallback complete. Only the border glyphs should
    // disappear when the desktop draws the outline.
    let header: String = surface.cells.row(0).map(|c| c.symbol()).collect();
    let (left, _) = header.split_once("Settings").expect("terminal title");
    let title = NativeRect::new(left.chars().count() as f32 * cw, 0.0, 8.0 * cw, ch);
    let masked = |area: NativeRect| {
        surface.primitives.iter().any(|op| {
            let NativePrimitive::Box {
                replace: Some(mask),
                clip,
                ..
            } = op
            else {
                return false;
            };
            let overlap = mask.intersection(*clip).intersection(area);
            overlap.width > 0.0 && overlap.height > 0.0
        })
    };
    assert!(masked(NativeRect::new(0.0, 0.0, cw, ch)));
    assert!(
        !masked(title)
            || surface.primitives.iter().any(|op| matches!(op,
                NativePrimitive::Text { text, .. } if text == "Settings"
            )),
        "native border erased the embedded title"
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
    assert_outer_border(&frame.surfaces[1], frame.cell_size);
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

#[test]
fn only_a_frame_flush_with_the_overlay_becomes_its_outline() {
    #[derive(Clone, Copy)]
    enum Panel {
        Wrapped(u16),
        Popover,
        Toast,
    }

    impl Component for Panel {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            if matches!(self, Self::Toast) {
                ctx.toast().push(
                    Toast::new("Updated")
                        .title(Some("Settings"))
                        .copyable(true)
                        .width(Length::Px(24))
                        .frame_style(Style::new().bg(Color::Blue).fg(Color::White))
                        .chrome(OverlayChrome::subtle()),
                );
            }
            Update::none()
        }
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let style = Style::new()
                .bg(Color::Rgb(24, 28, 38))
                .fg(Color::Rgb(240, 90, 110));
            let panel = Frame::new().title("Settings").style(style);
            match self {
                // Rozi's picker places a titled frame in a borderless modal.
                Self::Wrapped(padding) => Modal::new()
                    .border(false)
                    .padding(*padding)
                    .width(Length::Px(24))
                    .height(Length::Px(5))
                    .frame_style(style)
                    .chrome(OverlayChrome::soft())
                    .child(
                        panel.child(
                            List::new()
                                .border(false)
                                .scrollbar(true)
                                .scrollbar_config(
                                    ScrollbarConfig::new()
                                        .variant(ScrollbarVariant::Integrated)
                                        .thumb('▐')
                                        .thumb_style(Style::new().fg(Color::Cyan)),
                                )
                                .items((0..10).map(|i| ListItem::new(format!("Entry {i}")))),
                        ),
                    )
                    .into(),
                Self::Toast => Text::new("Base").into(),
                Self::Popover => Popover::new()
                    .open(true)
                    .trigger(Text::new("Menu"))
                    .chrome(OverlayChrome::subtle())
                    .content(
                        panel
                            .child(Text::new("Theme"))
                            .width(Length::Px(24))
                            .height(Length::Px(3)),
                    )
                    .into(),
            }
        }
    }

    let mut profile = profile();
    profile.native_rendering = true;
    for panel in [
        Panel::Wrapped(0),
        Panel::Popover,
        Panel::Toast,
        Panel::Wrapped(1),
    ] {
        let mut app = HostedApp::new(App::new(), panel, (), profile, ()).unwrap();
        app.advance_clock(std::time::Duration::from_millis(250));
        app.advance().unwrap();
        let frame = app.frame().unwrap().unwrap();
        let surface = &frame.surfaces[1];
        if matches!(panel, Panel::Wrapped(1)) {
            assert_eq!(surface.cells.cell(1, 1).unwrap().symbol(), "┌");
            assert!(!surface.primitives.iter().any(|op| matches!(op,
                NativePrimitive::Box { rect, stroke: Some(_), .. } if rect.x == 0.0 && rect.y == 0.0
            )), "an inset frame must not add a border to a borderless dialog");
            continue;
        }
        assert_outer_border(surface, frame.cell_size);
        let cw = frame.cell_size.width as f32;
        let width = surface.cells.width();
        match panel {
            Panel::Wrapped(_) => {
                let thumb = surface.cells.cell(width - 1, 1).unwrap();
                assert_eq!(thumb.symbol(), "▐");
                assert!(surface.primitives.iter().any(|op| matches!(op,
                    NativePrimitive::Box { rect, fill, .. }
                    if *fill == thumb.fg() && (rect.x + rect.width - f32::from(width)*cw).abs() < 0.01
                )), "integrated scrollbar must reach the right edge");
            }
            Panel::Toast => {
                let mut visible = String::new();
                for (x, cell) in surface.cells.row(0).enumerate() {
                    let px = x as f32 * cw;
                    if !surface.primitives.iter().any(|op| {
                        matches!(op,
                            NativePrimitive::Box { replace:Some(r),.. }
                            if r.y == 0.0 && r.x <= px && r.x + r.width > px
                        )
                    }) {
                        if cell.symbol() == "⧉" {
                            assert_eq!(x, usize::from(width - 2), "copy hit target");
                        }
                        visible.push_str(cell.symbol());
                    }
                }
                assert_eq!(visible, "Settings⧉", "one clickable copy action");
            }
            Panel::Popover => {}
        }
    }
}
