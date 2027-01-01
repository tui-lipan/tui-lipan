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
fn badges_and_private_use_icons_keep_their_cells_beside_shaped_text() {
    struct Labels;
    impl Component for Labels {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            VStack::new()
                .child(
                    Frame::new().border(false).height(Length::Px(1)).child(
                        Badge::new(" rozi ")
                            .style(Style::new().bg(Color::Blue))
                            .height(Length::Px(1)),
                    ),
                )
                .child(Text::new("\u{e0b0} main"))
                .child(Text::new("\u{f06e4} demo"))
                .child(Text::new("\u{100000} test"))
                .child(Button::filled("\u{f06e4} Open").padding(0))
                .child(Text::new("Plain label"))
                .into()
        }
    }
    let mut options = profile();
    options.native_rendering = true;
    options.native_text = true;
    let mut app = HostedApp::new(App::new(), Labels, (), options, ()).unwrap();
    let frame = app.frame().unwrap().unwrap();
    let surface = &frame.surfaces[0];
    for (row, label) in [
        "rozi",
        "\u{e0b0} main",
        "\u{f06e4} demo",
        "\u{100000} test",
        "\u{f06e4} Open",
    ]
    .iter()
    .enumerate()
    {
        let cells: String = surface.cells.row(row as u16).map(|c| c.symbol()).collect();
        assert_eq!(cells.trim(), *label);
    }
    let shaped: Vec<_> = surface
        .primitives
        .iter()
        .filter_map(|op| match op {
            NativePrimitive::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(shaped, ["Plain label"]);
}

#[test]
fn status_bar_rounding_and_insets_keep_distinct_end_colors_and_original_cells() {
    const LEFT: Color = Color::Rgb(180, 90, 75);
    const RIGHT: Color = Color::Rgb(65, 110, 180);
    struct Bars;
    impl Component for Bars {
        type Properties = ();
        type State = (bool, bool);
        type Message = (bool, bool);
        fn create_state(&self, _: &()) -> Self::State {
            (false, false)
        }
        fn update(&mut self, ends: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = ends;
            Update::render()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            let bar = || {
                StatusBar::new()
                    .rounded(ctx.state.0)
                    .inset_ends(ctx.state.1)
                    .padding(0)
                    .left(Text::new(" A ").style(Style::new().bg(LEFT)))
                    .right(Text::new(" B ").style(Style::new().bg(RIGHT)))
            };
            VStack::new()
                .child(bar())
                .child(bar().center(Text::new("center")))
                .child(bar().right(Text::new("▌").style(Style::new().bg(RIGHT))))
                .into()
        }
    }

    let mut options = profile();
    options.native_rendering = true;
    options.columns = 20;
    let mut app = HostedApp::new(App::new(), Bars, (), options, ()).unwrap();
    for (rounded, inset_ends, inset, radius) in [
        (false, false, 0., 0.),
        (true, false, 0., 10.),
        (true, true, 4.5, 5.5),
        (false, true, 4.5, 0.),
        (false, false, 0., 0.),
    ] {
        app.runner.core.ctx.link().send((rounded, inset_ends));
        app.advance().unwrap();
        let frame = app.frame().unwrap().expect("changed bar paint");
        let surface = &frame.surfaces[0];
        assert_eq!(surface.damage, Damage::Full);
        assert_eq!(surface.cells.cell(19, 2).unwrap().symbol(), "▌");
        for row in [0, 1] {
            assert_eq!(surface.cells.cell(1, row).unwrap().symbol(), "A");
            assert_eq!(surface.cells.cell(18, row).unwrap().symbol(), "B");
            let y = f32::from(row) * 20.;
            for (x, color) in [(0., LEFT), (190., RIGHT)] {
                assert_eq!(
                    surface.primitives.iter().any(|op| matches!(op,
                        NativePrimitive::Box { rect, clip, fill, radius: r, .. }
                        if *fill == color && *r == radius
                            && *rect == NativeRect::new(inset, y, 200. - 2. * inset, 20.)
                            && *clip == NativeRect::new(x, y, 10., 20.)
                    )),
                    rounded || inset_ends
                );
            }
        }
        let masks = surface
            .primitives
            .iter()
            .filter(|op| matches!(op, NativePrimitive::Mask { .. }))
            .count();
        assert_eq!(masks, if rounded || inset_ends { 4 } else { 0 });
        let generation = frame.generation;
        app.presented(generation, PresentOutcome::Presented);
    }
}

#[test]
fn native_text_and_controls_follow_the_host_and_the_current_view() {
    struct Reader;

    impl Component for Reader {
        type Properties = ();
        type State = bool;
        type Message = ();
        fn create_state(&self, _: &()) -> bool {
            true
        }
        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state = !ctx.state;
            Update::render()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            ctx.set_native_rendering(ctx.state);
            VStack::new()
                .child(Text::new("Label"))
                .child(Button::filled("Open").padding(0))
                .child(Slider::new(0.0).show_value(false))
                .child(DocumentView::new("office אבג 界abc").scrollbar(false))
                .into()
        }
    }

    let mut options = profile();
    options.columns = 10;
    options.native_paragraphs = true;
    let host = |opts| HostedApp::new(App::new(), Reader, (), opts, ()).unwrap();
    options.native_text = true;
    let mut grid = host(options);
    let frame = grid.frame().unwrap().unwrap();
    assert!(frame.surfaces[0].primitives.is_empty());
    assert!(frame.surfaces[0].paragraphs.is_empty());

    options.native_rendering = true;
    for (native_text, paragraphs) in [(false, false), (true, false), (false, true), (true, true)] {
        options.native_text = native_text;
        options.native_paragraphs = paragraphs;
        let mut app = host(options);
        for enabled in [true, false, true] {
            app.advance().unwrap();
            let frame = app.frame().unwrap().expect("native drawing changed");
            let surface = &frame.surfaces[0];
            assert_eq!(surface.damage, Damage::Full);
            assert_eq!(
                surface
                    .primitives
                    .iter()
                    .any(|op| matches!(op, NativePrimitive::Box { .. })),
                enabled
            );
            let shaped = |prefix: &str| {
                surface.primitives.iter().any(|op| {
                    matches!(op, NativePrimitive::Text { text, .. } if text.starts_with(prefix))
                })
            };
            assert_eq!(shaped("Label"), enabled && native_text);
            assert_eq!(shaped("Open"), enabled && native_text);
            assert_eq!(shaped("office"), enabled && (native_text || paragraphs));
            assert_eq!(!surface.paragraphs.is_empty(), enabled && paragraphs);
            if !enabled {
                assert!(surface.primitives.is_empty());
            }
            let generation = frame.generation;
            app.presented(generation, PresentOutcome::Presented);
            app.runner.core.ctx.link().send(());
        }
    }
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

fn assert_outer_border(surface: &Surface<'_>, cell: PixelSize) -> NativeRect {
    let cw = cell.width as f32;
    let ch = cell.height as f32;
    let bounds = NativeRect::new(
        0.0,
        0.0,
        f32::from(surface.cells.width()) * cw,
        f32::from(surface.cells.height()) * ch,
    );

    let body = surface
        .primitives
        .iter()
        .find_map(|op| match op {
            NativePrimitive::Contour { rect, clip } if *clip == bounds => Some(*rect),
            _ => None,
        })
        .expect("outer contour");
    assert_eq!(body.y, ch * 0.5);
    assert_eq!(
        body.y + body.height,
        bounds.height,
        "the unlabeled footer stays at the outer edge"
    );
    let corner = surface.cells.cell(0, 0).unwrap();
    match corner.symbol() {
        "┌" => assert_eq!(
            surface.corner_radius, 0.0,
            "plain border clipped by a rounded layer"
        ),
        "╭" => assert!(surface.corner_radius > 0.0),
        other => panic!("unexpected corner {other:?}"),
    }
    assert!(surface.primitives.iter().any(|op| matches!(op,
        NativePrimitive::Box { rect, radius, stroke: Some((color, width)), .. }
            if *rect == body && *radius == surface.corner_radius && *color == corner.fg() && *width > 0.0
    )), "the border must follow the surface and its resolved cell color");

    // Keep the terminal fallback complete. Only the border glyphs should
    // disappear when the desktop draws the outline.
    let header: String = surface.cells.row(0).map(|c| c.symbol()).collect();
    let (left, _) = header.split_once("Settings").expect("terminal title");
    let title = NativeRect::new(left.chars().count() as f32 * cw, 0.0, 8.0 * cw, ch);
    let masked = |area: NativeRect| {
        surface.primitives.iter().any(|op| {
            let NativePrimitive::Mask {
                rect: mask,
                clip,
                glyphs: true,
            } = op
            else {
                return false;
            };
            let overlap = mask.intersection(*clip).intersection(area);
            overlap.width > 0.0 && overlap.height > 0.0
        })
    };
    assert!(masked(NativeRect::new(0.0, 0.0, cw, ch)));
    assert!(!masked(title), "native border erased the embedded title");
    assert!(
        surface.primitives.iter().any(|op| matches!(op,
            NativePrimitive::Label { rect, clip, overlay: true, footer: false, offset_x: 0., .. }
            if *rect == title && *clip == title
        )),
        "the title must be visible at its original cell position"
    );
    body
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
    for surface in &frame.surfaces {
        assert!(
            !surface
                .primitives
                .iter()
                .any(|op| matches!(op, NativePrimitive::Text { .. }))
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
        let body = assert_outer_border(surface, frame.cell_size);
        let cw = frame.cell_size.width as f32;
        let width = surface.cells.width();
        match panel {
            Panel::Wrapped(_) => {
                let thumb = surface.cells.cell(width - 1, 1).unwrap();
                assert_eq!(thumb.symbol(), "▐");
                assert!(surface.primitives.iter().any(|op| matches!(op,
                    NativePrimitive::Accent { rect, fill, .. }
                    if *fill == thumb.fg() && rect.width==5. && rect.x+rect.width==f32::from(width)*cw && rect.x+0.5*rect.width==body.x+body.width-0.5
                )), "integrated scrollbar must be centered on the stroke");
            }
            Panel::Toast => {
                let mut visible = String::new();
                for (x, cell) in surface.cells.row(0).enumerate() {
                    let px = x as f32 * cw;
                    if !surface.primitives.iter().any(|op| {
                        matches!(op,
                            NativePrimitive::Mask {rect:r,glyphs:true,..}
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

#[test]
fn footer_and_header_move_independently_without_reflowing_content() {
    struct Dialog(bool, bool);
    impl Component for Dialog {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let style = Style::new().fg(Color::Red).bg(Color::Blue);
            let mut frame = Frame::new().style(style).padding((0, 1));
            if self.0 {
                frame = frame.title(" Keybindings ");
            }
            if self.1 {
                frame = frame.footer_right("Options");
            }
            Modal::new()
                .border(false)
                .padding(0)
                .width(Length::Px(24))
                .height(Length::Px(5))
                .frame_style(style)
                .chrome(OverlayChrome::soft())
                .child(frame.child(Text::new("Search")))
                .into()
        }
    }
    let mut profile = profile();
    profile.native_rendering = true;
    for (header, footer) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut app = HostedApp::new(App::new(), Dialog(header, footer), (), profile, ()).unwrap();
        let frame = app.frame().unwrap().unwrap();
        let overlay = &frame.surfaces[1];
        assert_eq!(overlay.cells.cell(2, 1).unwrap().symbol(), "S");
        let body = overlay
            .primitives
            .iter()
            .find_map(|p| match p {
                NativePrimitive::Contour { rect, .. } => Some(rect),
                _ => None,
            })
            .unwrap();
        assert_eq!(body.y, if header { 10. } else { 0. });
        assert_eq!(body.y + body.height, if footer { 90. } else { 100. });
        assert_eq!(
            overlay.primitives.iter().any(|op| matches!(
                op,
                NativePrimitive::Label {
                    footer: true,
                    overlay: true,
                    offset_x: 0.,
                    rect, clip,
                    ..
                } if rect.x == 160. && rect == clip
            )),
            footer
        );
        if header {
            assert!(
                overlay.primitives.iter().any(|op| matches!(op,
                    NativePrimitive::Label { footer: false, rect, clip, offset_x: 0., .. }
                    if rect.x == 10. && rect.width == 130. && rect == clip
                )),
                "only the title cells, including the authored spaces, interrupt the rule"
            );
        }
    }
}

#[cfg(all(feature = "native-pane", feature = "terminal"))]
fn roundtrip_pane(
    frame: &crate::host::PresentationFrame<'_>,
    cell: PixelSize,
) -> crate::host::PreparedPane {
    use crate::host::PaneFrame;
    let mut bytes = Vec::new();
    PaneFrame::capture(frame)
        .unwrap()
        .write_to(&mut bytes)
        .unwrap();
    PaneFrame::read_from(&bytes[..]).unwrap().prepare(cell, &[])
}

#[test]
fn native_paragraphs_reflow_whole_visible_prose_and_map_mixed_direction_hits() {
    use crate::host::NativeCluster;

    struct Prose;
    impl Component for Prose {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            DocumentView::new("office אבג 界abc\nnext line")
                .scrollbar(false)
                .into()
        }
    }
    let mut options = profile();
    options.columns = 10;
    options.native_rendering = true;
    options.native_text = true;
    let host = |opts| HostedApp::new(App::new(), Prose, (), opts, ()).unwrap();
    let mut ordinary = host(options);
    let fallback = ordinary.frame().unwrap().unwrap();
    let cells = fallback.surfaces[0].cells;
    assert!(fallback.surfaces[0].paragraphs.is_empty());
    options.native_text = false;
    options.native_paragraphs = true;
    let mut app = host(options);
    let frame = app.frame().unwrap().unwrap();
    let surface = &frame.surfaces[0];
    assert_eq!(surface.primitives, fallback.surfaces[0].primitives);
    let [paragraph] = surface.paragraphs else {
        panic!("expected exactly one paragraph: {:?}", surface.primitives);
    };
    assert_eq!(paragraph.text(), "office אבג 界abc");
    assert_eq!(paragraph.primitives.len(), 2);
    assert!(paragraph.reflow(|_| f32::NAN).is_none());
    assert!(
        paragraph
            .reflow(|s| s.chars().count() as f32 * 25.0)
            .is_none()
    );
    let fixed = paragraph
        .reflow(|s| s.chars().count() as f32 * 10.0)
        .unwrap();
    assert_eq!(
        fixed.iter().map(|line| line.text).collect::<Vec<_>>(),
        ["office אבג", "界abc"]
    );
    let lines = paragraph
        .reflow(|s| s.chars().count() as f32 * 5.0)
        .unwrap();
    let [line] = lines.as_slice() else {
        panic!("narrow font should fit one line");
    };
    let cluster = |text: &str, advance, rtl| {
        let start = line.text.find(text).unwrap();
        NativeCluster {
            bytes: start..start + text.len(),
            advance,
            rtl,
        }
    };
    let clusters = [
        cluster("ffi", 5.0..20.0, false),
        cluster("אבג", 35.0..50.0, true),
        cluster("界", 55.0..65.0, false),
    ];
    let hit = |x| line.hit_test(x, 10.0, &clusters).unwrap();
    let symbol = |x| cells.cell(hit(x).column, hit(x).row).unwrap().symbol();
    assert_eq!(symbol(19.0), "i");
    assert_eq!(symbol(36.0), "ג");
    assert_eq!(symbol(49.0), "א");
    assert_eq!(symbol(56.0), "界");
    assert_eq!(hit(56.0).row, 1);
    assert_eq!(hit(62.0).column, hit(56.0).column + 1);
    assert_eq!(hit(90.0).column, hit(62.0).column);
    assert!(line.hit_test(20.0, 10.0, &[]).is_none());
    assert!(line.hit_test(-1.0, 0.0, &clusters).is_none());
    assert!(line.hit_test(1.0, 20.0, &clusters).is_none());

    #[cfg(all(feature = "native-pane", feature = "terminal"))]
    {
        use crate::host::{PixelPoint, PixelRect};
        let zoom = PixelSize {
            width: 15,
            height: 30,
        };
        let prepared = roundtrip_pane(&frame, zoom);
        let layers = prepared.surfaces(
            PixelPoint { x: 30, y: 0 },
            PixelRect {
                x: 30,
                y: 0,
                width: 150,
                height: 300,
            },
            zoom,
            1,
        );
        let rebuilt = &layers[0].paragraphs[0];
        assert_eq!(rebuilt.text(), paragraph.text());
        assert_eq!(rebuilt.rect.width, 150.0);
        let shaped = rebuilt.reflow(|s| s.chars().count() as f32 * 5.0).unwrap();
        assert_eq!(shaped[0].hit_test(56.0, 10.0, &clusters), Some(hit(56.0)));
        let clipped = prepared.surfaces(
            layers[0].origin,
            PixelRect {
                height: 30,
                ..layers[0].clip
            },
            zoom,
            1,
        );
        assert!(clipped[0].paragraphs.is_empty());
        assert_eq!(clipped[0].primitives, layers[0].primitives);
    }

    // A narrow font could collapse both source rows into the clipped
    // top row. Preserve each line and its own hit targets during motion.
    use crate::host::{HostEvent, HostScroll, ScrollDelta};
    options.rows = 2;
    let mut scrolling = host(options);
    assert_eq!(scrolling.advance().unwrap(), Wait::Now);
    let initial = scrolling.frame().unwrap().unwrap();
    let paragraph = &initial.surfaces[0].paragraphs[0];
    assert_eq!(
        paragraph
            .reflow(|s| s.chars().count() as f32 * 5.0)
            .unwrap()
            .len(),
        1
    );
    let generation = initial.generation;
    scrolling.presented(generation, PresentOutcome::Presented);
    for offset in [-6, -12] {
        scrolling.dispatch(HostEvent::Scroll(HostScroll::new(
            ScrollDelta::Pixels { x: 0.0, y: -6.0 },
            2,
            1,
        )));
        assert_eq!(scrolling.advance().unwrap(), Wait::Now);
        let frame = scrolling.frame().unwrap().unwrap();
        let moving = &frame.surfaces[1];
        assert_eq!(moving.origin.y - moving.clip.y, offset);
        assert!(moving.paragraphs.is_empty());
        assert!(moving.primitives.iter().any(|op| matches!(op,
            NativePrimitive::Text { text, rect, .. } if text.contains("界abc") && rect.y == 20.0)));
        let generation = frame.generation;
        scrolling.presented(generation, PresentOutcome::Presented);
    }

    options.rows = 1;
    let mut clipped = host(options);
    let frame = clipped.frame().unwrap().unwrap();
    assert!(frame.surfaces[0].paragraphs.is_empty());
}

#[test]
fn scrolling_reflows_only_the_visible_interior_of_a_long_paragraph() {
    use crate::host::{HostEvent, HostScroll, ScrollDelta};

    struct Long;
    impl Component for Long {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            DocumentView::new("aaaaaaa bbbbbbb ccccccc ddddddd eeeeeee fffffff ggggggg hhhhhhh")
                .scroll_offset(2)
                .scrollbar(false)
                .into()
        }
    }

    let mut options = profile();
    options.columns = 8;
    options.rows = 4;
    options.native_rendering = true;
    options.native_text = true;
    options.native_paragraphs = true;
    for (delta, interior) in [
        (-6., "ddddddd eeeeeee fffffff"),
        (6., "ccccccc ddddddd eeeeeee"),
    ] {
        let mut app = HostedApp::new(App::new(), Long, (), options, ()).unwrap();
        app.advance().unwrap();
        let initial = app.frame().unwrap().unwrap();
        let paragraph = &initial.surfaces[0].paragraphs[0];
        assert_eq!(
            paragraph.text().trim_end(),
            "ccccccc ddddddd eeeeeee fffffff"
        );
        let generation = initial.generation;
        app.presented(generation, PresentOutcome::Presented);
        for _ in 0..2 {
            app.dispatch(HostEvent::Scroll(HostScroll::new(
                ScrollDelta::Pixels { x: 0.0, y: delta },
                2,
                1,
            )));
            app.advance().unwrap();
            let frame = app.frame().unwrap().unwrap();
            let surface = &frame.surfaces[1];
            let [paragraph] = surface.paragraphs else {
                panic!("expected reflow between the moving edges")
            };
            let lines = paragraph.reflow(|s| s.len() as f32 * 3.).unwrap();
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].text, interior);
            // The final word's glyphs moved up two rows. Their target must
            // stay fixed in the viewport as the surface slides past the pointer.
            let last = interior.len() - 7;
            let hit = lines[0]
                .hit_test(
                    54.,
                    21.,
                    &[crate::host::NativeCluster {
                        bytes: last..last + 1,
                        advance: 48.0..51.0,
                        rtl: false,
                    }],
                )
                .unwrap();
            let input_y = surface.input_origin(frame.cell_size).y + i32::from(hit.row) * 20;
            assert_eq!(input_y, if delta < 0. { 60 } else { 40 });
            #[cfg(all(feature = "native-pane", feature = "terminal"))]
            {
                let cell = frame.cell_size;
                let pane = roundtrip_pane(&frame, cell);
                let layers =
                    pane.surfaces(crate::host::PixelPoint::default(), surface.clip, cell, 1);
                assert_eq!(layers[1].paragraphs[0].text(), paragraph.text());
                assert_eq!(layers[1].input_origin(cell), surface.input_origin(cell));
            }
            assert_eq!(paragraph.rect, NativeRect::new(0., 20., 80., 60.));
            assert!(surface.origin.y + paragraph.rect.y as i32 >= surface.clip.y);
            assert!(
                surface.origin.y + (paragraph.rect.y + paragraph.rect.height) as i32
                    <= surface.clip.y + surface.clip.height as i32
            );
            let generation = frame.generation;
            app.presented(generation, PresentOutcome::Presented);
        }
    }
}

#[cfg(feature = "markdown")]
#[test]
fn selecting_reflowed_markdown_moves_highlights_with_the_original_cells() {
    use crate::core::event::MouseButton;
    use crate::host::{HostEvent, HostPointer, HostPointerKind, NativeCluster, NativeFont};

    struct Rich;
    impl Component for Rich {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            DocumentView::new("one **two** *three* 界abc אבג `end`")
                .markdown()
                .selection_style(Style::new().bg(Color::Blue))
                .scrollbar(false)
                .into()
        }
    }

    let mut options = profile();
    options.columns = 14;
    options.native_rendering = true;
    options.native_text = true;
    options.native_paragraphs = true;
    let mut app = HostedApp::new(App::new(), Rich, (), options, ()).unwrap();
    app.advance().unwrap();
    let frame = app.frame().unwrap().unwrap();
    let paragraph = &frame.surfaces[0].paragraphs[0];
    assert!(
        paragraph.reflow(|_| 1.).is_none(),
        "a plain host must not lose styles"
    );
    let measure = |text: &str, spans: &[crate::host::NativeSpan]| {
        assert_eq!(spans[0].start, 0);
        for span in spans {
            assert!(text.is_char_boundary(span.start as usize));
            assert!((span.start as usize) < text.len());
        }
        text.chars().count() as f32 * 5.
    };
    let lines = paragraph.reflow_styled(measure).unwrap();
    let [line] = lines.as_slice() else {
        panic!("the measured text fits on one line")
    };
    assert_eq!(line.text, "one two three 界abc אבג end");
    let style_at = |s: &str| {
        line.spans
            .iter()
            .rfind(|span| span.start as usize <= line.text.find(s).unwrap())
            .unwrap()
    };
    assert!(style_at("two").bold);
    assert!(style_at("three").italic);
    assert_eq!(style_at("end").font, NativeFont::Mono);
    let cluster = |word: &str, advance| {
        let start = line.text.find(word).unwrap();
        NativeCluster {
            bytes: start..start + word.len(),
            advance,
            rtl: false,
        }
    };
    let clusters = [cluster("t", 20.0..25.0), cluster("a", 75.0..80.0)];
    let map = line.hit_map();
    let generation = frame.generation;
    app.presented(generation, PresentOutcome::Presented);

    for (kind, x, row) in [
        (HostPointerKind::Down(MouseButton::Left), 21., 0),
        (HostPointerKind::Drag(MouseButton::Left), 76., 1),
    ] {
        let hit = map.hit_test(x, 10., &clusters).unwrap();
        assert_eq!(hit.row, row);
        app.dispatch(HostEvent::Pointer(HostPointer::new(
            kind, hit.column, hit.row,
        )));
    }
    app.advance().unwrap();
    let selected = app.frame().unwrap().unwrap();
    let surface = &selected.surfaces[0];
    assert_eq!(surface.damage, Damage::Full);
    let paragraph = &surface.paragraphs[0];
    assert!(paragraph.backdrop.is_some());
    let lines = paragraph.reflow_styled(measure).unwrap();
    let line = &lines[0];
    let highlighted = |word: &str| {
        line.spans
            .iter()
            .rfind(|span| span.start as usize <= line.text.find(word).unwrap())
            .unwrap()
            .background
    };
    assert_eq!(highlighted("one"), None);
    assert_eq!(highlighted("two"), Some(Color::Blue));
    assert_eq!(highlighted("界"), Some(Color::Blue));
    assert_eq!(highlighted("end"), None);
}

#[test]
fn shaped_drag_uses_the_visual_row_and_the_nearest_grapheme_boundary() {
    use crate::core::event::MouseButton::Left;
    use crate::host::{HostEvent, HostPointer, HostPointerKind, NativeCluster, NativeTextHit};
    use std::{cell::RefCell, rc::Rc};

    struct Prose(Rc<RefCell<String>>);
    impl Component for Prose {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let selected = self.0.clone();
            DocumentView::new("header\nab👩‍💻wxyz ABCDEFGH\ntrailer")
                .scrollbar(false)
                .on_select(Callback::new(
                    move |event: crate::widgets::DocumentSelectEvent| {
                        *selected.borrow_mut() = event.selected_text.to_string();
                    },
                ))
                .into()
        }
    }

    let mut options = profile();
    options.columns = 8;
    options.rows = 3;
    options.native_rendering = true;
    options.native_text = true;
    options.native_paragraphs = true;
    let selected = Rc::new(RefCell::new(String::new()));
    let mut app = HostedApp::new(App::new(), Prose(selected.clone()), (), options, ()).unwrap();
    app.advance().unwrap();
    let frame = app.frame().unwrap().unwrap();
    let [paragraph] = frame.surfaces[0].paragraphs else {
        panic!("expected reflow, found {:?}", frame.surfaces[0].primitives)
    };
    let lines = paragraph
        .reflow_styled(|s, _| s.chars().count() as f32 * 4.)
        .unwrap();
    let [line] = lines.as_slice() else {
        panic!("expected a single line")
    };
    assert_eq!(line.text, "ab👩‍💻wxyz ABCDEFGH");
    let emoji = NativeCluster {
        bytes: 2..2 + "👩‍💻".len(),
        advance: 8.0..16.0,
        rtl: false,
    };
    let map = line.hit_map();
    let generation = frame.generation;
    app.presented(generation, PresentOutcome::Presented);
    let at = |kind, hit: NativeTextHit| {
        let mut pointer = HostPointer::new(kind, 0, 1);
        pointer.set_text_hit(hit.fraction >= 0.5);
        pointer.column = hit.column;
        pointer.row = hit.row;
        HostEvent::Pointer(pointer)
    };
    let hit = |x| map.hit_test(x, 25., std::slice::from_ref(&emoji)).unwrap();
    // Hit the right half of the first cell, then the left half of the second.
    app.dispatch(at(HostPointerKind::Down(Left), hit(11.)));
    app.dispatch(at(HostPointerKind::Drag(Left), hit(13.)));
    app.advance().unwrap();
    assert_eq!(selected.borrow().as_str(), "👩‍💻");

    // The last glyph occupies the final cell of the scrollable viewport, but
    // both drag reports are on the interior row of the shaped paragraph.
    app.dispatch(at(HostPointerKind::Drag(Left), hit(10.)));
    app.dispatch(at(HostPointerKind::Drag(Left), map.end_hit()));
    app.advance().unwrap();
    assert_eq!(selected.borrow().as_str(), "👩‍💻wxyz ABCDEFGH");
    assert!(!app.runner.stationary_drag_autoscroll_pending());
}

#[cfg(feature = "markdown")]
#[test]
fn reflow_keeps_link_targets_and_preformatted_code_in_their_source_lines() {
    use crate::core::event::MouseButton::Left;
    use crate::host::{HostEvent, HostPointer, HostPointerKind, NativeCluster, NativeFont};
    use std::{cell::RefCell, rc::Rc};

    #[derive(Clone, Default)]
    struct Page(Rc<RefCell<Option<std::sync::Arc<str>>>>);
    impl Component for Page {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let clicked = self.0.clone();
            DocumentView::new(
                "See these [döcs](https://example.org)\n\n```rust\n    let    n = 1;\n}\n```",
            )
            .markdown()
            .scrollbar(false)
            .on_click(Callback::new(move |event: crate::DocumentClickEvent| {
                *clicked.borrow_mut() = event.link;
            }))
            .into()
        }
    }

    let mut options = profile();
    options.columns = 10;
    options.native_rendering = true;
    options.native_paragraphs = true;
    let page = Page::default();
    let host = |opts| HostedApp::new(App::new(), page.clone(), (), opts, ()).unwrap();
    let mut ordinary = host(options);
    let fallback = ordinary.frame().unwrap().unwrap();
    assert!(
        !fallback.surfaces[0]
            .primitives
            .iter()
            .any(|op| matches!(op, NativePrimitive::Text{ text, .. } if text.contains("döcs")))
    );

    options.native_links = true;
    let mut app = host(options);
    app.advance().unwrap();
    let frame = app.frame().unwrap().unwrap();
    let surface = &frame.surfaces[0];
    let [prose, code, brace] = surface.paragraphs else {
        panic!(
            "expected a linked paragraph and two code lines, got {:?}",
            surface.paragraphs
        );
    };
    #[cfg(all(feature = "native-pane", feature = "terminal"))]
    {
        use crate::host::PixelPoint;
        let prepared = roundtrip_pane(&frame, options.cell_size);
        let layers = prepared.surfaces(PixelPoint::default(), surface.clip, options.cell_size, 1);
        let rebuilt = &layers[0];
        assert_eq!(rebuilt.paragraphs[1].text(), code.text());
        let shaped = rebuilt.paragraphs[0]
            .reflow_styled(|s, _| s.chars().count() as f32 * 5.)
            .unwrap();
        assert_eq!(
            shaped[0]
                .underlines(rebuilt.cells)
                .map(|(range, _, _)| &shaped[0].text[range])
                .collect::<String>(),
            "döcs"
        );
    }
    assert_eq!(code.text(), "    let    n = 1;");
    assert_eq!(brace.text(), "}");
    assert_eq!(code.rect.x, 10.);
    assert_eq!(code.rect.width, 90.);
    assert!(code.reflow_styled(|_, _| 91.).is_none());
    for width in [5., 10.] {
        let lines = code
            .reflow_styled(|s, runs| {
                assert!(runs.iter().all(|span| span.font == NativeFont::Mono));
                s.len() as f32 * width
            })
            .unwrap();
        assert_eq!(
            lines.iter().map(|line| line.text).collect::<String>(),
            code.text()
        );
        assert_eq!(lines.len(), if width == 5. { 1 } else { 2 });
    }

    let lines = prose
        .reflow_styled(|s, _| s.chars().count() as f32 * 5.)
        .unwrap();
    let line = &lines[0];
    assert_eq!(line.text, "See these döcs");
    assert_eq!(
        line.underlines(surface.cells)
            .map(|(range, _, _)| &line.text[range])
            .collect::<String>(),
        "döcs"
    );
    let cluster = NativeCluster {
        bytes: 11..13,
        advance: 55.0..60.0,
        rtl: false,
    };
    let hit = line.hit_test(56., 10., &[cluster]).unwrap();
    assert_eq!(hit.row, 1);
    let generation = frame.generation;
    app.presented(generation, PresentOutcome::Presented);
    for kind in [HostPointerKind::Down(Left), HostPointerKind::Up(Left)] {
        let mut pointer = HostPointer::new(kind, 5, 0);
        pointer.set_text_hit(false);
        pointer.column = hit.column;
        pointer.row = hit.row;
        app.dispatch(HostEvent::Pointer(pointer));
    }
    app.advance().unwrap();
    assert_eq!(page.0.borrow().as_deref(), Some("https://example.org"));
}
