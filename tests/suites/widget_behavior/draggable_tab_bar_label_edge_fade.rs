//! Single-line label presentation through the draggable tab renderer.

use std::time::Duration;

use tui_lipan::LabelPresentation;
use tui_lipan::core::event::MouseKind;
use tui_lipan::prelude::*;
use tui_lipan::{CapturedFrame, MouseEvent, TestBackend};

const PANEL: Color = Color::Rgb(30, 34, 46);
const FG: Color = Color::Rgb(200, 210, 230);

#[derive(Clone, Copy)]
struct FadeBar {
    fade: bool,
    fade_width: u16,
    marquee: bool,
}

impl Component for FadeBar {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let mut presentation = LabelPresentation::new();
        if self.fade {
            presentation = presentation.fade_overflow(self.fade_width);
        }
        let bar = DraggableTabBar::new()
            .tabs([DraggableTab::new("ABCDEFGHIJKLMNOP")])
            .selected(0)
            .focusable(false)
            .draggable(false)
            .divider(' ')
            .tab_max_width(Some(8))
            .label_presentation(presentation)
            .hover_marquee(self.marquee)
            .show_close_buttons(false)
            .show_overflow_controls(false)
            .show_file_icons(false)
            .style(Style::new().fg(FG).bg(PANEL))
            .hover_style(Style::new())
            .tab_hover_style(Style::new().fg(FG).bg(PANEL))
            .active_style(Style::new().fg(FG).bg(PANEL));
        bar.into()
    }
}

fn backend(app: FadeBar) -> TestBackend<FadeBar> {
    let mut backend = TestBackend::new(app);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    });
    backend.render();
    backend
}

fn render(app: FadeBar) -> CapturedFrame {
    backend(app).capture_frame()
}

fn rgb(color: Color) -> (i32, i32, i32) {
    match color {
        Color::Rgb(r, g, b) => (i32::from(r), i32::from(g), i32::from(b)),
        other => panic!("expected an RGB colour, got {other:?}"),
    }
}

fn distance_to_panel(color: Color) -> i32 {
    let (r, g, b) = rgb(color);
    let (pr, pg, pb) = rgb(PANEL);
    (r - pr).abs() + (g - pg).abs() + (b - pb).abs()
}

fn hover_first_tab(backend: &mut TestBackend<FadeBar>) {
    backend
        .send_mouse(MouseEvent {
            x: 2,
            y: 0,
            kind: MouseKind::Moved,
            mods: Default::default(),
        })
        .expect("hover the first tab");
}

#[test]
fn a_truncated_label_fades_toward_the_tab_background() {
    let frame = render(FadeBar {
        fade: true,
        fade_width: 4,
        marquee: false,
    });

    // Label columns run from the leading pad at 0 to the trailing pad at 9.
    assert_eq!(
        frame.cell(8, 0).symbol,
        "H",
        "the clipped label has no ellipsis"
    );
    assert_eq!(frame.cell(1, 0).fg, FG, "the head keeps its colour");
    assert_eq!(
        frame.cell(4, 0).fg,
        FG,
        "the ramp leaves the interior alone"
    );

    let ramp_start = distance_to_panel(frame.cell(5, 0).fg);
    let ramp_end = distance_to_panel(frame.cell(8, 0).fg);
    assert!(
        ramp_start < distance_to_panel(FG),
        "the last columns move toward the background"
    );
    assert!(
        ramp_end < ramp_start,
        "the fade deepens toward the clipped edge"
    );
}

#[test]
fn without_edge_fade_a_truncated_label_keeps_its_colour() {
    let frame = render(FadeBar {
        fade: false,
        fade_width: 4,
        marquee: false,
    });

    assert_eq!(frame.cell(8, 0).symbol, "…");
    assert_eq!(
        frame.cell(8, 0).fg,
        FG,
        "the fade is opt-in and leaves the tail alone when disabled"
    );
}

#[test]
fn marquee_left_fade_transitions_gradually() {
    let mut backend = backend(FadeBar {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    hover_first_tab(&mut backend);
    backend.capture_frame();
    backend.advance(Duration::from_millis(570));
    let start = distance_to_panel(backend.capture_frame().cell(1, 0).fg);
    backend.advance(Duration::from_millis(60));
    let middle = distance_to_panel(backend.capture_frame().cell(1, 0).fg);
    backend.advance(Duration::from_millis(90));
    let end = distance_to_panel(backend.capture_frame().cell(1, 0).fg);
    assert!(start > middle && middle > end, "{start}, {middle}, {end}");
}

#[test]
fn a_hover_marquee_holds_at_the_tail_and_resets_on_leave() {
    let mut backend = backend(FadeBar {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    hover_first_tab(&mut backend);
    backend.capture_frame();
    backend.advance(Duration::from_millis(800));
    backend.capture_frame();
    backend.advance(Duration::from_millis(450));
    let tail = backend.capture_frame();
    assert_eq!(tail.cell(1, 0).symbol, "I");
    assert!(distance_to_panel(tail.cell(1, 0).fg) < distance_to_panel(FG));
    backend.advance(Duration::from_millis(180));
    let settled = backend.capture_frame();
    assert_eq!(settled.cell(8, 0).symbol, "P");
    assert_eq!(settled.cell(8, 0).fg, FG);
    backend
        .send_mouse(MouseEvent {
            x: 19,
            y: 0,
            kind: MouseKind::Moved,
            mods: Default::default(),
        })
        .unwrap();
    let reset = backend.capture_frame();
    assert_eq!(reset.cell(1, 0).symbol, "A");
    assert_eq!(reset.cell(1, 0).fg, FG);
    assert!(distance_to_panel(reset.cell(8, 0).fg) < distance_to_panel(FG));
}

#[test]
fn a_zero_width_fade_is_a_no_op() {
    let frame = render(FadeBar {
        fade: true,
        fade_width: 0,
        marquee: false,
    });
    assert_eq!(frame.cell(8, 0).fg, FG);
}

#[test]
fn label_fade_follows_tab_effects_and_leaves_close_chrome_alone() {
    let mut backend = TestBackend::new(Mockup::new(|| {
        DraggableTabBar::new()
            .tab(
                DraggableTab::new("ABCDEFGHI")
                    .closeable(true)
                    .effect(VisualEffect::tint(Color::Red, 1.0).background_only()),
            )
            .tab_max_width(Some(8))
            .close_symbol("×")
            .label_presentation(LabelPresentation::new().fade_overflow(1))
            .style(Style::new().fg(FG).bg(PANEL))
            .active_style(Style::new().fg(FG).bg(PANEL))
            .close_style(Style::new().fg(FG))
            .into()
    }));
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(8, 0).symbol, "H");
    assert_eq!(frame.cell(8, 0).fg, FG.blend_toward(Color::Red, 0.5));
    assert_eq!(frame.cell(10, 0).symbol, "×");
    assert_eq!(frame.cell(10, 0).fg, FG);
}
