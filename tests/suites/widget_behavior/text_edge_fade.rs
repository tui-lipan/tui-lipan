//! Single-line label presentation through the Text renderer.

use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{CapturedFrame, TestBackend};
use tui_lipan::{EdgeFade, Edges, FadeTarget, LabelPresentation, Marquee};

const PANEL: Color = Color::Rgb(30, 34, 46);
const FG: Color = Color::Rgb(200, 210, 230);

#[derive(Clone)]
struct FadeText {
    fade: bool,
    fade_width: u16,
    marquee: Marquee,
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
        let text = Text::new("ABCDEFGHIJKLMNOP")
            .overflow(Overflow::Ellipsis)
            .width(Length::Px(8))
            .height(Length::Px(1))
            .style(Style::new().fg(FG).bg(PANEL))
            .marquee(self.marquee.clone());
        let text = if self.fade {
            text.fade_overflow(self.fade_width)
        } else {
            text
        };
        in_label_slot(text)
    }
}

fn in_label_slot(text: Text) -> Element {
    Canvas::new()
        .child_at(
            Rect {
                x: 0,
                y: 0,
                w: 8,
                h: 1,
            },
            text,
        )
        .into()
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
        marquee: Marquee::disabled(),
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
        marquee: Marquee::disabled(),
    });
    assert_eq!(frame.cell(7, 0).symbol, "…");
    assert_eq!(frame.cell(7, 0).fg, FG);
}

#[test]
fn marquee_left_fade_transitions_gradually() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: Marquee::default(),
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
fn marquee_right_fade_clears_on_the_first_frame_with_the_tail_visible() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 2,
        marquee: Marquee::default(),
    });
    let head = backend.capture_frame();
    assert_ne!(head.cell(7, 0).fg, FG);
    backend.advance(Duration::from_millis(1190));
    let tail = backend.capture_frame();
    assert_eq!(tail.cell(7, 0).symbol, "P");
    assert_eq!(tail.cell(7, 0).fg, FG);
}

#[test]
fn explicit_loop_uses_the_configured_styled_separator() {
    let mut backend = backend(FadeText {
        fade: false,
        fade_width: 2,
        marquee: Marquee::looping().separator(Span::new("|").style(Style::new().bold())),
    });
    assert_eq!(backend.capture_frame().cell(7, 0).symbol, "…");
    backend.advance(Duration::from_millis(1280));
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(0, 0).symbol, "J");
    assert_eq!(frame.cell(7, 0).symbol, "|");
    assert!(frame.cell(7, 0).modifiers.bold);
    backend.advance(Duration::from_millis(720));
    let wrapped = backend.capture_frame();
    assert_eq!(wrapped.cell(0, 0).symbol, "A");
    assert_eq!(wrapped.cell(7, 0).symbol, "H");
}

#[test]
fn looping_marquee_pauses_on_the_full_starting_window_between_laps() {
    let mut backend = backend(FadeText {
        fade: false,
        fade_width: 4,
        marquee: Marquee::looping().loop_delay(Duration::from_millis(450)),
    });
    assert_eq!(backend.capture_frame().cell(7, 0).symbol, "…");
    // 450 ms initial delay plus 19 columns at 90 ms brings the head back at 2160 ms.
    backend.advance(Duration::from_millis(2230));
    let paused = backend.capture_frame();
    assert_eq!(paused.cell(0, 0).symbol, "A");
    assert_eq!(paused.cell(7, 0).symbol, "H");
    backend.advance(Duration::from_millis(330));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "A");
    backend.advance(Duration::from_millis(160));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "B");
}

#[test]
fn the_left_fade_clears_on_the_first_frame_back_at_the_head() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 4,
        marquee: Marquee::looping().loop_delay(Duration::from_millis(450)),
    });
    let head = backend.capture_frame();
    assert_eq!(head.cell(0, 0).fg, FG);

    backend.advance(Duration::from_millis(1500));
    backend.capture_frame();
    backend.advance(Duration::from_millis(220));
    let scrolled = backend.capture_frame();
    assert_ne!(scrolled.cell(0, 0).fg, FG);

    // The title head enters from the right and reaches column 1 before the full wrap.
    backend.advance(Duration::from_millis(380));
    let entering = backend.capture_frame();
    assert_eq!(entering.cell(1, 0).symbol, "A");
    assert_eq!(entering.cell(1, 0).fg, FG);
    assert_ne!(entering.cell(7, 0).fg, FG);

    backend.advance(Duration::from_millis(130));
    let paused = backend.capture_frame();
    assert_eq!(paused.cell(0, 0).symbol, "A");
    assert_eq!(paused.cell(0, 0).fg, FG);
    assert_eq!(paused.cell(7, 0).symbol, "H");
    assert_ne!(paused.cell(7, 0).fg, FG);
}

#[test]
fn a_wrapping_edge_fade_stays_on_its_side_of_a_short_separator() {
    let mut backend = backend(FadeText {
        fade: true,
        fade_width: 4,
        marquee: Marquee::looping().separator(Span::new("·")),
    });
    backend.capture_frame();
    backend.advance(Duration::from_millis(1500));
    backend.capture_frame();
    backend.advance(Duration::from_millis(310));
    let wrapped = backend.capture_frame();
    assert_eq!(wrapped.cell(0, 0).symbol, "P");
    assert_ne!(wrapped.cell(0, 0).fg, FG);
    assert_eq!(wrapped.cell(1, 0).symbol, "·");
    assert_eq!(wrapped.cell(1, 0).fg, FG);
    assert_eq!(wrapped.cell(2, 0).symbol, "A");
    assert_eq!(wrapped.cell(2, 0).fg, FG);
    assert_ne!(wrapped.cell(7, 0).fg, FG);
}

#[test]
fn default_marquee_holds_at_the_tail_then_restarts() {
    let mut backend = backend(FadeText {
        fade: false,
        fade_width: 4,
        marquee: true.into(),
    });
    assert_eq!(backend.capture_frame().cell(7, 0).symbol, "…");
    backend.advance(Duration::from_millis(1190));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "I");
    backend.advance(Duration::from_millis(680));
    assert_eq!(backend.capture_frame().cell(0, 0).symbol, "I");
    backend.advance(Duration::from_millis(60));
    assert_eq!(backend.capture_frame().cell(7, 0).symbol, "…");
}

#[test]
fn a_zero_width_fade_is_a_no_op() {
    let frame = render(FadeText {
        fade: true,
        fade_width: 0,
        marquee: Marquee::disabled(),
    });
    assert_eq!(frame.cell(7, 0).fg, FG);
}

#[test]
fn explicit_ellipsis_survives_the_fade_fallback_for_default_colors() {
    let mut backend = TestBackend::new(Mockup::new(|| {
        in_label_slot(
            Text::new("ABCDEFGHI").presentation(
                LabelPresentation::new()
                    .overflow(Overflow::Ellipsis)
                    .overflow_effect(EdgeFade::new().width(2)),
            ),
        )
    }));
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(7, 0).symbol, "…");
    assert!(frame.cell(7, 0).modifiers.dim);
    assert!(!frame.cell(0, 0).modifiers.dim);
}

#[test]
fn edge_fade_can_use_a_fixed_color_within_effect_scope() {
    let mut backend = TestBackend::new(Mockup::new(|| {
        EffectScope::new()
            .effect(VisualEffect::edge_fade(
                EdgeFade::new()
                    .edges(Edges::LEFT)
                    .left(1)
                    .target(FadeTarget::Color(Color::Black)),
            ))
            .child(Text::new("ABCD").style(Style::new().fg(Color::White).bg(PANEL)))
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 4,
        h: 1,
    });
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(0, 0).fg, Color::Rgb(128, 128, 128));
    assert_eq!(frame.cell(0, 0).bg, PANEL);
    assert_eq!(frame.cell(3, 0).fg, Color::White);
}

#[test]
fn custom_label_effect_receives_unclipped_bounds_and_overflow() {
    use std::sync::Arc;
    use tui_lipan::{CellEffect, EffectCell, EffectContext, TerminalColor};

    #[derive(Debug)]
    struct MarkRightEdge;

    impl CellEffect for MarkRightEdge {
        fn apply(&self, cell: &mut EffectCell, ctx: &EffectContext) {
            let overflow = ctx.label_overflow.expect("label metadata");
            assert_eq!(overflow.hidden_start, 0);
            assert_eq!(overflow.hidden_end, 4);
            assert_eq!(ctx.bounds.w, 8);
            if ctx.x == ctx.bounds.x + 5 {
                cell.set_fg(TerminalColor::Red);
            }
        }
    }

    let mut backend = TestBackend::new(Mockup::new(|| {
        Canvas::new()
            .child_at(
                Rect {
                    x: 0,
                    y: 0,
                    w: 8,
                    h: 1,
                },
                Text::new("abcdefghijkl").presentation(
                    LabelPresentation::new()
                        .overflow(Overflow::Clip)
                        .overflow_effect(VisualEffect::Custom(Arc::new(MarkRightEdge))),
                ),
            )
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 6,
        h: 1,
    });
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(5, 0).symbol, "f");
    assert_eq!(frame.cell(5, 0).fg, Color::Red);
}

#[test]
fn edge_fade_respects_displayed_channels_on_reversed_text() {
    let fade = VisualEffect::edge_fade(EdgeFade::new().width(1));
    let blended = PANEL.blend_toward(FG, 0.5);
    for (effect, expected_background_field) in [
        (fade.clone(), blended),
        (fade.clone().foreground_only(), blended),
        (fade.background_only(), PANEL),
    ] {
        let mut backend = TestBackend::new(Mockup::new(move || {
            in_label_slot(
                Text::new("ABCDEFGHI")
                    .style(Style::new().fg(FG).bg(PANEL).reverse())
                    .presentation(
                        LabelPresentation::new()
                            .overflow(Overflow::Clip)
                            .overflow_effect(effect.clone()),
                    ),
            )
        }));
        backend.render();
        let frame = backend.capture_frame();
        let cell = frame.cell(7, 0);
        assert_eq!(cell.symbol, "H");
        assert!(cell.modifiers.reverse);
        assert_eq!(cell.fg, FG);
        assert_eq!(cell.bg, expected_background_field);
    }
}
