use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, ChartThreshold, Heatmap, Selector,
};

struct Change {
    view: fn(bool) -> Element,
    initial: (bool, bool),
}

impl Component for Change {
    type Properties = ();
    type Message = ();
    type State = (bool, bool);
    fn create_state(&self, _: &()) -> Self::State {
        self.initial
    }
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('u') => ctx.state.0 = true,
            KeyCode::Char('t') => ctx.state.1 = true,
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::full())
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let accent = if ctx.state.1 {
            Color::Magenta
        } else {
            Color::Cyan
        };
        ThemeProvider::new(Theme::custom(Color::White, Color::Black, accent))
            .child(
                (self.view)(ctx.state.0)
                    .key("subject")
                    .automation_id("subject"),
            )
            .into()
    }
}

fn assert_update(view: fn(bool) -> Element, setup: &[AutomationStep]) {
    let mount = |initial, w, h| {
        // The keys change styling while the pointer stays over the same subject.
        let mut session = AutomationSession::with_app(
            App::new().dismiss_hover_on_key(false),
            Change { view, initial },
            (),
            AutomationOptions::default().viewport(w, h),
        )
        .unwrap();
        session.execute_all(setup.iter().cloned()).unwrap();
        session
    };
    let mut live = mount((false, false), 50, 10);
    let fresh = mount((true, false), 50, 10);
    assert_ne!(
        live.snapshot().frame,
        fresh.snapshot().frame,
        "test change must be visible"
    );
    live.execute(AutomationStep::type_text("u")).unwrap();
    let compare = |live: &AutomationSession<Change>, fresh: &AutomationSession<Change>| {
        let a = live.snapshot();
        let b = fresh.snapshot();
        assert_eq!(a.frame.viewport, b.frame.viewport);
        assert_eq!(a.frame.plain_text(), b.frame.plain_text());
        for (i, (actual, expected)) in a.frame.cells.iter().zip(&b.frame.cells).enumerate() {
            assert_eq!(actual, expected, "cell {i}");
        }
        assert_eq!(a.semantics.root, b.semantics.root);
    };
    compare(&live, &fresh);
    for (step, theme, w, h) in [
        (AutomationStep::resize(29, 7), false, 29, 7),
        (AutomationStep::type_text("t"), true, 29, 7),
        (AutomationStep::resize(50, 10), true, 50, 10),
    ] {
        live.execute(step).unwrap();
        compare(&live, &mount((true, theme), w, h));
    }
}

fn paint(changed: bool) -> Style {
    Style::new().fg(if changed { Color::Green } else { Color::Red })
}

fn plot() -> Chart {
    Chart::new()
        .series([ChartSeries::new("x", [0.0, 10.0])])
        .show_legend(false)
}

#[test]
fn chart_threshold_label() {
    assert_update(
        |new| {
            plot()
                .thresholds([ChartThreshold::new(5.0).label(if new { "NEW" } else { "OLD" })])
                .into()
        },
        &[],
    );
}

#[test]
fn chart_threshold_color() {
    assert_update(
        |new| {
            plot()
                .thresholds([ChartThreshold::new(5.0).style(paint(new))])
                .into()
        },
        &[],
    );
}

#[test]
fn chart_series_color() {
    assert_update(
        |new| {
            plot()
                .series([ChartSeries::new("x", [0.0, 10.0]).style(paint(new))])
                .into()
        },
        &[],
    );
}

#[test]
fn heatmap_column_heading() {
    assert_update(
        |new| {
            Heatmap::new([[7.0]])
                .column_labels([if new { "NEW" } else { "OLD" }])
                .into()
        },
        &[],
    );
}

#[test]
fn heatmap_show_values() {
    assert_update(|new| Heatmap::new([[7.0]]).show_values(new).into(), &[]);
}

#[test]
fn graph_node_style() {
    assert_update(
        |new| {
            Graph::new()
                .root(GraphNode::new("Q").style(paint(new)))
                .into()
        },
        &[],
    );
}

#[test]
fn graph_node_focus() {
    assert_update(
        |new| {
            Graph::new()
                .focusable(true)
                .root(GraphNode::new("Q").focus_style(paint(new)))
                .into()
        },
        &[AutomationStep::focus(Selector::id("subject"))],
    );
}

#[test]
fn graph_node_hover() {
    assert_update(
        |new| {
            Graph::new()
                .root(GraphNode::new("Q").hover_style(paint(new)))
                .into()
        },
        &[AutomationStep::hover(Selector::point(2, 1))],
    );
}

#[test]
fn heatmap_precision() {
    assert_update(
        |new| {
            Heatmap::new([[0.01]])
                .show_values(true)
                .precision(if new { 2 } else { 1 })
                .into()
        },
        &[],
    );
}

struct Still(Element);
impl Component for Still {
    type Properties = ();
    type Message = ();
    type State = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
}

fn capture(element: impl Into<Element>, w: u16, h: u16) -> Vec<String> {
    let mut backend = tui_lipan::TestBackend::new(Still(element.into()));
    backend.set_viewport(Rect { x: 0, y: 0, w, h });
    backend.render();
    backend.capture_frame().to_fixed_grid_lines()
}

#[test]
fn window_maps_full_domain_and_keeps_short_series_at_true_indices() {
    let chart = Chart::new()
        .series([
            ChartSeries::new("five", [0.0; 5]),
            ChartSeries::new("three", [1.0; 3]).point_char('X'),
        ])
        .show_grid(false)
        .show_legend(false)
        .x_axis(ChartAxis::new().range(100.0, 200.0).label("TIME"))
        .y_axis(ChartAxis::new().label("VALUE").precision(3))
        .viewport_start(1)
        .viewport_len(Some(3))
        .height(Length::Flex(1));
    let rows = capture(chart.clone(), 29, 8);
    assert!(rows[0].starts_with("VALUE"), "{rows:#?}");
    assert!(rows[1].contains("1.000"), "{rows:#?}");
    assert_eq!(
        rows[1].chars().position(|ch| ch == 'X'),
        Some(18),
        "{rows:#?}"
    );
    assert!(
        rows[6].trim_start().starts_with("125") && rows[6].ends_with("175"),
        "{rows:#?}"
    );
    assert!(rows[7].contains("TIME"));
    let custom = capture(
        chart.x_axis(
            ChartAxis::new()
                .range(100.0, 200.0)
                .tick_labels(["始", "終"]),
        ),
        29,
        8,
    );
    assert!(
        custom[7].contains("始") && custom[7].contains("終") && !custom[7].contains("125"),
        "{custom:#?}"
    );
}

#[test]
fn chart_gaps_break_line_and_braille_and_skip_bars() {
    for mode in [
        ChartSeriesMode::Line,
        ChartSeriesMode::Braille,
        ChartSeriesMode::Bars,
    ] {
        let chart = Chart::new()
            .series([ChartSeries::new("gaps", [0.2, f64::NAN, f64::INFINITY, 0.8]).mode(mode)])
            .show_grid(false)
            .show_legend(false)
            .x_axis(ChartAxis::new().show(false))
            .y_axis(ChartAxis::new().show(false))
            .height(Length::Flex(1));
        let rows = capture(chart, 13, 4);
        assert!(rows.iter().any(|r| !r.trim().is_empty()));
        assert!(
            rows.iter()
                .all(|r| r.chars().skip(1).take(11).all(|c| c == ' ')),
            "{mode:?}: {rows:#?}"
        );
    }
}

#[test]
fn empty_and_single_sample_windows_do_not_invent_a_second_endpoint() {
    let chart = Chart::new()
        .series([ChartSeries::new("one", [0.5])])
        .x_axis(ChartAxis::new().range(-1.0, 1.0).precision(1))
        .y_axis(ChartAxis::new().show(false))
        .show_legend(false)
        .show_grid(false)
        .height(Length::Flex(1));
    let single = capture(chart.clone(), 15, 2);
    assert_eq!(single[1], "-1.0───────────");
    let empty = capture(chart.clone().viewport_start(1), 15, 2);
    assert!(empty[1].chars().all(|c| c == '─'));
    let tiny = capture(chart, 1, 1);
    assert!(tiny[0].trim().is_empty());
}

#[test]
fn heatmap_marks_overflow_and_missing_cells_instead_of_fabricating_numbers() {
    let rows = capture(
        Heatmap::new([vec![0.01, 0.02, 12345.0], vec![0.0, f64::NAN]])
            .cell_width(4)
            .show_values(true),
        12,
        2,
    );
    assert_eq!(rows[0], "0.010.02   …");
    assert_eq!(rows[1], " 0.0   —   —");
}

#[test]
fn precision_for_both_steps_and_explicit_override() {
    let rows = capture(
        VStack::new()
            .child(Slider::new(0.01).step(0.01))
            .child(Slider::new(0.02).step(1.0).key_step(0.01))
            .child(rsx! {
                Slider {
                    value: 0.02,
                    precision: 3,
                    step: 0.1,
                    key: "fixed",
                }
            })
            .child(ProgressBar::new(0.1234).step(0.0001).show_percentage(true))
            .child(ui! { ProgressBar::new(0.1234).show_percentage(true).precision(1) }),
        32,
        5,
    );
    for (row, want) in rows
        .iter()
        .zip(["0.01", "0.02", "0.020", "12.34%", "12.3%"])
    {
        assert!(row.trim_end().ends_with(want), "{rows:#?}");
    }
}

#[test]
fn signed_sparkline_scales_before_downsampling() {
    let samples = [-0.5, -0.5, 0.0, 0.0, 0.5, 0.5];
    let row = capture(
        Sparkline::from_f64(samples)
            .max_points(3)
            .bars(['a', 'b', 'c']),
        3,
        1,
    );
    assert_eq!(row[0], "abc");
    let row = capture(
        Sparkline::from_f64_range([-4.5, -0.25, 0.0, 0.25, 7.5], -0.5, 0.5)
            .bars(['a', 'b', 'c', 'd', 'e']),
        5,
        1,
    );
    assert_eq!(row[0], "abcde");
}

#[test]
fn pointer_geometry_reserves_the_formatted_value_width() {
    use std::{cell::Cell, rc::Rc};
    use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};

    let result = Rc::new(Cell::new(-1.0));
    let slider_value = Rc::clone(&result);
    let progress_value = Rc::clone(&result);
    // 11 slider stops or 10 progress units. In each case x=5 means one half.
    let slider = Slider::new(0.0)
        .max(1.0)
        .step(0.01)
        .on_change(Callback::new(move |v| slider_value.set(v)))
        .precision(3);
    let progress = ProgressBar::new(0.0)
        .show_percentage(true)
        .draggable(true)
        .on_change(Callback::new(move |e: ProgressEvent| {
            progress_value.set(e.progress)
        }))
        .precision(2);
    for (element, w) in [(slider, 17), (progress, 18)] {
        let mut backend = tui_lipan::TestBackend::new(Still(element));
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w,
            h: 1,
        });
        backend.render();
        for kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            backend
                .send_mouse(MouseEvent {
                    x: 5,
                    y: 0,
                    kind,
                    mods: KeyMods::NONE,
                })
                .unwrap();
        }
        assert_eq!(result.replace(-1.0), 0.5, "width {w}");
    }
}

#[test]
fn a_flexible_sparkline_keeps_the_newest_samples_that_fit_after_resizing() {
    let mut session = AutomationSession::new(
        Still(
            Sparkline::new([0, 1, 2, 3, 4, 5, 6, 7])
                .min(0)
                .max(7)
                .width(Length::Flex(1))
                .into(),
        ),
        AutomationOptions::default().viewport(4, 1),
    )
    .unwrap();
    assert_eq!(session.snapshot().frame.plain_text().trim_end(), "▅▆▇█");
    session.execute(AutomationStep::resize(6, 1)).unwrap();
    assert_eq!(session.snapshot().frame.plain_text().trim_end(), "▃▄▅▆▇█");
}
