//! Verifies `DraggableTabBar::label_edge_fade`: a tab label cut off by `tab_max_width` or by a
//! running hover marquee fades its foreground toward the tab background at the clipped edge,
//! instead of ending hard. The fade tracks the clip: the head fades once a marquee has scrolled
//! text out of view, and the right edge stops fading when the tail comes into view.

use std::time::Duration;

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
        DraggableTabBar::new()
            .tabs([DraggableTab::new("ABCDEFGHIJKLMNOP")])
            .selected(0)
            .focusable(false)
            .draggable(false)
            .divider(' ')
            .tab_max_width(Some(8))
            .hover_marquee(self.marquee)
            .label_edge_fade(self.fade)
            .label_edge_fade_width(self.fade_width)
            .show_close_buttons(false)
            .show_overflow_controls(false)
            .show_file_icons(false)
            .style(Style::new().fg(FG).bg(PANEL))
            .hover_style(Style::new())
            .tab_hover_style(Style::new().fg(FG).bg(PANEL))
            .active_style(Style::new().fg(FG).bg(PANEL))
            .into()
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
fn marquee_right_fade_transitions_out_before_the_tail() {
    let mut backend = backend(FadeBar {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    hover_first_tab(&mut backend);
    backend.capture_frame();
    backend.advance(Duration::from_millis(990));
    let start = distance_to_panel(backend.capture_frame().cell(8, 0).fg);
    backend.advance(Duration::from_millis(90));
    let middle = distance_to_panel(backend.capture_frame().cell(8, 0).fg);
    backend.advance(Duration::from_millis(90));
    let end = distance_to_panel(backend.capture_frame().cell(8, 0).fg);
    assert!(start < middle && middle < end, "{start}, {middle}, {end}");
    assert_eq!(end, distance_to_panel(FG));
}

#[test]
fn marquee_loops_forward_through_a_separator() {
    let mut backend = backend(FadeBar {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    hover_first_tab(&mut backend);
    backend.capture_frame();
    backend.advance(Duration::from_millis(1170));
    assert_eq!(backend.capture_frame().cell(1, 0).symbol, "I");
    backend.advance(Duration::from_millis(90));
    assert_eq!(backend.capture_frame().cell(1, 0).symbol, "J");
    backend.advance(Duration::from_millis(90));
    let wrapping = backend.capture_frame();
    assert_eq!(wrapping.cell(1, 0).symbol, "K");
    assert_eq!(wrapping.cell(8, 0).symbol, "·");
    assert!(wrapping.cell(8, 0).modifiers.dim);
    assert!(!wrapping.cell(1, 0).modifiers.dim);
    backend.advance(Duration::from_millis(630));
    assert_eq!(backend.capture_frame().cell(1, 0).symbol, "·");
    backend.advance(Duration::from_millis(180));
    let head = backend.capture_frame();
    assert_eq!(head.cell(1, 0).symbol, "A");
    assert_eq!(head.cell(1, 0).fg, FG);
    assert!(distance_to_panel(head.cell(8, 0).fg) < distance_to_panel(FG));
    backend.advance(Duration::from_millis(90));
    assert_eq!(backend.capture_frame().cell(1, 0).symbol, "B");
}

#[test]
fn marquee_separator_is_dim_without_edge_fade() {
    let mut backend = backend(FadeBar {
        fade: false,
        fade_width: 2,
        marquee: true,
    });
    hover_first_tab(&mut backend);
    backend.capture_frame();
    backend.advance(Duration::from_millis(1350));
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(8, 0).symbol, "·");
    assert!(frame.cell(8, 0).modifiers.dim);
    assert!(!frame.cell(1, 0).modifiers.dim);
}

#[test]
fn a_marquee_fades_the_scrolled_out_head_and_the_clipped_tail() {
    let mut backend = backend(FadeBar {
        fade: true,
        fade_width: 2,
        marquee: true,
    });
    hover_first_tab(&mut backend);
    backend.capture_frame();
    // Five start-pause steps then one scroll step: the window is no longer at the head.
    backend.advance(Duration::from_millis(800));
    let frame = backend.capture_frame();

    assert!(
        distance_to_panel(frame.cell(1, 0).fg) < distance_to_panel(FG),
        "text scrolled off the left edge fades in"
    );
    assert!(
        distance_to_panel(frame.cell(8, 0).fg) < distance_to_panel(FG),
        "the tail is still clipped, so it fades too"
    );
    assert_eq!(
        frame.cell(4, 0).fg,
        FG,
        "the visible interior keeps its colour"
    );

    // Past the end of the scroll the tail is in view, so only the head stays faded.
    backend.advance(Duration::from_millis(370));
    let frame = backend.capture_frame();
    assert!(
        distance_to_panel(frame.cell(1, 0).fg) < distance_to_panel(FG),
        "the head is still clipped"
    );
    assert_eq!(
        frame.cell(8, 0).fg,
        FG,
        "the right fade stops once the tail is visible"
    );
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
