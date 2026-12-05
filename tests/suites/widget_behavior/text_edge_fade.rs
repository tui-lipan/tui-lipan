//! Verifies `Text::edge_fade`: clipped single-line text fades toward its background at the
//! clipped edge, for both the ellipsis path and a running marquee. The fade follows the clip,
//! so a marquee dims the head it has scrolled away and stops dimming the tail once it is visible.

use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{CapturedFrame, TestBackend};

const PANEL: Color = Color::Rgb(30, 34, 46);
const FG: Color = Color::Rgb(200, 210, 230);

#[derive(Clone, Copy)]
struct FadeText {
    fade: bool,
    fade_width: u16,
    marquee: bool,
}

impl Component for FadeText {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Canvas::new()
            .child_at(
                Rect {
                    x: 0,
                    y: 0,
                    w: 8,
                    h: 1,
                },
                Text::new("ABCDEFGHIJKLMNOP")
                    .overflow(Overflow::Ellipsis)
                    .width(Length::Px(8))
                    .style(Style::new().fg(FG).bg(PANEL))
                    .edge_fade(self.fade)
                    .edge_fade_width(self.fade_width)
                    .marquee(self.marquee),
            )
            .into()
    }
}

fn backend(app: FadeText) -> TestBackend<FadeText> {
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

fn render(app: FadeText) -> CapturedFrame {
    backend(app).capture_frame()
}

fn distance_to_panel(color: Color) -> i32 {
    let Color::Rgb(r, g, b) = color else {
        panic!("expected an RGB colour, got {color:?}");
    };
    let Color::Rgb(pr, pg, pb) = PANEL else {
        unreachable!();
    };
    (i32::from(r) - i32::from(pr)).abs()
        + (i32::from(g) - i32::from(pg)).abs()
        + (i32::from(b) - i32::from(pb)).abs()
}

#[test]
fn truncated_text_fades_at_the_clipped_edge() {
    let frame = render(FadeText {
        fade: true,
        fade_width: 4,
        marquee: false,
    });

    assert_eq!(
        frame.cell(7, 0).symbol,
        "H",
        "the clipped label has no ellipsis"
    );
    assert_eq!(frame.cell(0, 0).fg, FG, "the head keeps its colour");
    assert_eq!(
        frame.cell(3, 0).fg,
        FG,
        "the ramp leaves the interior alone"
    );

    let ramp_start = distance_to_panel(frame.cell(4, 0).fg);
    let ramp_end = distance_to_panel(frame.cell(7, 0).fg);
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
fn without_edge_fade_truncated_text_keeps_its_colour() {
    let frame = render(FadeText {
        fade: false,
        fade_width: 4,
        marquee: false,
    });
    assert_eq!(frame.cell(7, 0).symbol, "…");
    assert_eq!(frame.cell(7, 0).fg, FG);
}

#[test]
fn marquee_left_fade_transitions_gradually() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(570));
    let start = distance_to_panel(backend.capture_frame().cell(0, 0).fg);
    backend.advance(Duration::from_millis(60));
    let middle = distance_to_panel(backend.capture_frame().cell(0, 0).fg);
    backend.advance(Duration::from_millis(90));
    let end = distance_to_panel(backend.capture_frame().cell(0, 0).fg);
    assert!(start > middle && middle > end, "{start}, {middle}, {end}");
}

#[test]
fn marquee_right_fade_transitions_out_before_the_tail() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(990));
    let start = distance_to_panel(backend.capture_frame().cell(7, 0).fg);
    backend.advance(Duration::from_millis(90));
    let middle = distance_to_panel(backend.capture_frame().cell(7, 0).fg);
    backend.advance(Duration::from_millis(90));
    let end = distance_to_panel(backend.capture_frame().cell(7, 0).fg);
    assert!(start < middle && middle < end, "{start}, {middle}, {end}");
    assert_eq!(end, distance_to_panel(FG));
}

#[test]
fn marquee_loops_forward_through_a_separator() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(1170));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "I");
    backend.advance(Duration::from_millis(90));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "J");
    backend.advance(Duration::from_millis(90));
    let wrapping = backend.capture_frame();
    assert_eq!(wrapping.cell(0, 0).symbol, "K");
    assert_eq!(wrapping.cell(7, 0).symbol, "·");
    assert!(wrapping.cell(7, 0).modifiers.dim);
    assert!(!wrapping.cell(0, 0).modifiers.dim);
    backend.advance(Duration::from_millis(630));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "·");
    backend.advance(Duration::from_millis(180));
    let head = backend.capture_frame();
    assert_eq!(head.cell(0, 0).symbol, "A");
    assert_eq!(head.cell(0, 0).fg, FG);
    assert!(distance_to_panel(head.cell(7, 0).fg) < distance_to_panel(FG));
    backend.advance(Duration::from_millis(90));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "B");
}

#[test]
fn marquee_separator_is_dim_without_edge_fade() {
    let mut backend = backend(FadeText {
        fade: false,
        fade_width: 2,
        marquee: true,
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(1350));
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(7, 0).symbol, "·");
    assert!(frame.cell(7, 0).modifiers.dim);
    assert!(!frame.cell(0, 0).modifiers.dim);
}

#[test]
fn looping_marquee_fades_the_edges_through_the_wrap() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(1200));
    let right_start = distance_to_panel(backend.capture_frame().cell(7, 0).fg);
    backend.advance(Duration::from_millis(120));
    let right_end = distance_to_panel(backend.capture_frame().cell(7, 0).fg);
    assert!(right_start > right_end);

    backend.advance(Duration::from_millis(660));
    let left_start = distance_to_panel(backend.capture_frame().cell(0, 0).fg);
    backend.advance(Duration::from_millis(120));
    let left_end = distance_to_panel(backend.capture_frame().cell(0, 0).fg);
    assert!(left_start < left_end);
}

#[test]
fn a_text_marquee_fades_the_scrolled_out_head_and_the_clipped_tail() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(800));
    let frame = backend.capture_frame();

    assert!(
        distance_to_panel(frame.cell(0, 0).fg) < distance_to_panel(FG),
        "text scrolled off the left edge fades in"
    );
    assert!(
        distance_to_panel(frame.cell(7, 0).fg) < distance_to_panel(FG),
        "the tail is still clipped, so it fades too"
    );
    assert_eq!(
        frame.cell(3, 0).fg,
        FG,
        "the visible interior keeps its colour"
    );

    backend.advance(Duration::from_millis(370));
    let frame = backend.capture_frame();
    assert!(
        distance_to_panel(frame.cell(0, 0).fg) < distance_to_panel(FG),
        "the head is still clipped"
    );
    assert_eq!(
        frame.cell(7, 0).fg,
        FG,
        "the right fade stops once the tail is visible"
    );
}

#[test]
fn a_zero_width_fade_is_a_no_op() {
    let frame = render(FadeText {
        fade: true,
        fade_width: 0,
        marquee: false,
    });
    assert_eq!(frame.cell(7, 0).fg, FG);
}
