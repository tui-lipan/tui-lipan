use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, Chart, ChartAxis, ChartSeries,
    ChartThreshold, Graph, GraphNode, Heatmap, Selector, SemanticNode, SemanticRole, Sparkline,
};

struct Swap(fn(bool) -> Element);

impl Component for Swap {
    type Message = ();
    type Properties = ();
    type State = bool;

    fn create_state(&self, _: &()) -> bool {
        false
    }

    fn update(&mut self, (): (), ctx: &mut Context<Self>) -> Update {
        ctx.state = true;
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .child((self.0)(ctx.state))
            .child(
                Button::new("Next")
                    .on_click(ctx.link().callback(|_| ()))
                    .automation_id("next"),
            )
            .into()
    }
}

fn session(view: fn(bool) -> Element) -> AutomationSession<Swap> {
    let options = AutomationOptions::default().viewport(60, 24);
    AutomationSession::new(Swap(view), options).unwrap()
}

fn next(app: &mut AutomationSession<Swap>) {
    app.execute(AutomationStep::click(Selector::id("next")))
        .unwrap();
}

fn image(app: &AutomationSession<Swap>) -> &SemanticNode {
    let mut nodes = app.snapshot().semantics.nodes();
    nodes.find(|n| n.role == SemanticRole::Image).unwrap()
}

fn value(app: &AutomationSession<Swap>) -> &str {
    image(app).value.as_ref().unwrap().text.as_deref().unwrap()
}

#[test]
fn a_chart_summary_covers_axes_gaps_the_visible_window_and_updates() {
    let mut app = session(|updated| {
        let load = if updated {
            vec![9.0, 3.0, -7.25, f64::NAN]
        } else {
            vec![9.0, -4.0, f64::NAN, 1.5]
        };
        Chart::new()
            .series([
                ChartSeries::new("Load", load),
                ChartSeries::new("Idle", [0.0, f64::NAN, f64::NAN, f64::NAN]),
            ])
            .viewport_start(1)
            .viewport_len(Some(3))
            .x_axis(ChartAxis::new().label("Day").tick_labels(["Tue", "Thu"]))
            .y_axis(ChartAxis::new().label("Delta").range(-10.0, 10.0))
            .thresholds([ChartThreshold::new(5.0).label("Limit")])
            .into()
    });
    assert_eq!(image(&app).name.as_deref(), Some("Chart"));
    assert_eq!(
        value(&app),
        "X axis Day, Tue to Thu. Y axis Delta, -10 to 10. Samples 2 to 4 of 4. \
         Load: latest 1.5, range -4 to 1.5, 1 missing. Idle: no data. Threshold Limit at 5"
    );
    next(&mut app);
    assert!(value(&app).contains("Load: latest missing, range -7.25 to 3, 1 missing"));
}

#[test]
fn a_chart_summary_stays_short_for_many_series_and_samples() {
    let app = session(|_| {
        let samples: std::sync::Arc<[f64]> = (0..50_000).map(f64::from).collect();
        Chart::new()
            .series(
                (0..40).map(|i| ChartSeries::new(format!("s{i}"), []).data_arc(samples.clone())),
            )
            .into()
    });
    assert!(value(&app).ends_with("32 more series"), "{}", value(&app));
    assert!(value(&app).len() < 400);
}

#[test]
fn a_sparkline_reports_the_samples_it_was_given_not_the_scaled_ones() {
    // Both sets scale to the same integers, so only the summary tells them apart.
    let mut app = session(|updated| {
        let scale = if updated { 2.0 } else { 1.0 };
        Sparkline::from_f64([-0.5 * scale, f64::NAN, 0.75 * scale, 0.0]).into()
    });
    assert_eq!(image(&app).name.as_deref(), Some("Sparkline"));
    assert_eq!(
        value(&app),
        "3 samples, latest 0, range -0.5 to 0.75, 1 missing"
    );
    next(&mut app);
    assert_eq!(
        value(&app),
        "3 samples, latest 0, range -1 to 1.5, 1 missing"
    );

    let app = session(|_| Sparkline::new([3, 9_007_199_254_740_993]).into());
    assert!(value(&app).contains("latest 9007199254740993, range 3 to"));
}

#[test]
fn a_heatmap_summary_locates_the_extremes_and_counts_missing_cells() {
    let mut app = session(|updated| {
        let late = if updated { -8.0 } else { f64::NAN };
        Heatmap::new([vec![1.0, 4.0, late], vec![-2.5, 4.0]])
            .row_labels(["Mon", "Tue"])
            .column_labels(["AM", "PM"])
            .into()
    });
    assert_eq!(
        value(&app),
        "2 rows by 3 columns. Highest 4 at Mon, PM. Lowest -2.5 at Tue, AM. 2 missing"
    );
    next(&mut app);
    assert!(value(&app).ends_with("Lowest -8 at Mon, column 3. 1 missing"));
}

#[test]
fn sensitive_displays_withhold_their_summary() {
    let app = session(|_| Element::from(Sparkline::new([41, 42])).sensitive_value(true));
    assert_eq!(image(&app).value.as_ref().unwrap().text, None);
    // A container covers what it holds, including overlays drawn outside it.
    let secrets = || {
        VStack::new()
            .child(Sparkline::new([41, 42]))
            .child(Slider::new(41.0))
            .child(Input::new("41"))
            .child(
                Graph::new()
                    .root(GraphNode::new("41").child(GraphNode::new("42")))
                    .focusable(true),
            )
    };
    let hold = |content: Element| Element::from(VStack::new().child(content)).sensitive_value(true);
    for view in [
        hold(secrets().into()),
        hold(Modal::new().child(secrets()).into()),
        hold(
            Popover::new()
                .trigger(Button::new("Open"))
                .content(secrets())
                .open(true)
                .into(),
        ),
    ] {
        let app = AutomationSession::new(
            tui_lipan::Mockup::new(move || view.clone()),
            AutomationOptions::default().viewport(60, 24),
        )
        .unwrap();
        let mut values = 0;
        for node in app.snapshot().semantics.nodes() {
            values += usize::from(node.value.is_some());
            let text = node.value.as_ref().and_then(|value| value.text.as_ref());
            assert!(text.is_none() && node.text.is_none(), "{node:?}");
            assert!(node.range.is_none(), "{node:?}");
            assert_eq!(node.description, None);
        }
        assert!(values >= 3, "the widgets are in the tree");
    }
}

#[test]
fn summaries_skip_what_a_display_cannot_draw() {
    let app = session(|_| {
        Chart::new()
            .x_axis(ChartAxis::new().tick_labels(["Mon"]))
            .y_axis(ChartAxis::new().range(f64::NAN, f64::INFINITY))
            .thresholds([
                ChartThreshold::new(f64::NAN).label("Bad"),
                ChartThreshold::new(2.0),
            ])
            .into()
    });
    assert_eq!(value(&app), "X axis Mon. No data. Threshold at 2");

    let app = session(|_| Sparkline::from_f64([1.0, 2.0, f64::NAN]).into());
    assert_eq!(
        value(&app),
        "2 samples, latest missing, range 1 to 2, 1 missing"
    );
    let app = session(|_| {
        let mut spark = Sparkline::from_f64([-5.0, 5.0]);
        spark.data = [10, 20, 30].into();
        spark.into()
    });
    assert_eq!(value(&app), "3 samples, latest 30, range 10 to 30");
}

#[test]
fn a_graph_value_follows_the_focused_path_through_repeated_labels() {
    let mut app = session(|_| {
        let branch = |name: &'static str| GraphNode::new(name).child(GraphNode::new("leaf"));
        Graph::new()
            .root(GraphNode::new("root").child(branch("a")).child(branch("b")))
            .focusable(true)
            .automation_id("graph")
    });
    app.execute(AutomationStep::focus(Selector::id("graph")))
        .unwrap();
    for (key, expected) in [
        ("key:down", "a. root → a. a → leaf"),
        ("key:down", "leaf. a → leaf"),
        ("key:up", "a. root → a. a → leaf"),
        ("key:right", "b. root → b. b → leaf"),
        ("key:down", "leaf. b → leaf"),
    ] {
        app.execute_script(key).unwrap();
        assert_eq!(value(&app), expected);
    }
    let whole = image(&app).description.as_deref().unwrap();
    assert!(whole.contains("a → leaf") && whole.contains("root → b"));
}

#[cfg(feature = "qr-code")]
#[test]
fn a_qr_code_is_a_named_image_that_keeps_its_payload_private() {
    use tui_lipan::QrCode;
    let app = session(|_| QrCode::new("WIFI:P:hunter2;;").into());
    let qr = image(&app);
    assert_eq!(qr.name.as_deref(), Some("QR code"));
    assert!(qr.value.is_none() && qr.description.is_none() && qr.text.is_none());

    // The fallback speaks for itself.
    let app = session(|_| {
        QrCode::new("https://tui-lipan.dev")
            .fit_within((4, 4))
            .fallback(Text::new("Open tui-lipan.dev"))
            .into()
    });
    let mut nodes = app.snapshot().semantics.nodes();
    assert!(nodes.any(|n| n.name.as_deref() == Some("Open tui-lipan.dev")));
    let mut nodes = app.snapshot().semantics.nodes();
    assert!(nodes.all(|n| n.role != SemanticRole::Image));
}

#[cfg(feature = "diff-view")]
mod diff {
    use super::*;
    use tui_lipan::{DiffView, DiffViewBackend, DiffViewMode};

    fn diff(updated: bool) -> DiffView {
        let after = if updated {
            "one\nTWO\nthree\n"
        } else {
            "one\nTWO\nthree\nfour\nfive\n"
        };
        DiffView::new().before("one\ntwo\nthree\n").after(after)
    }

    fn pane<'a>(app: &'a AutomationSession<Swap>, name: &str) -> &'a SemanticNode {
        let mut nodes = app.snapshot().semantics.nodes();
        nodes.find(|n| n.name.as_deref() == Some(name)).unwrap()
    }

    fn lines(node: &SemanticNode) -> Vec<(Option<&str>, &str)> {
        let text = node.text.as_ref().unwrap();
        text.lines
            .iter()
            .map(|line| (line.marker.as_deref(), line.text.as_str()))
            .collect()
    }

    #[test]
    fn diff_panes_report_source_lines_and_what_changed_on_them() {
        let unified: [fn(bool) -> Element; 2] = [
            |updated| diff(updated).mode(DiffViewMode::Unified).into(),
            |updated| {
                diff(updated)
                    .mode(DiffViewMode::Unified)
                    .backend(DiffViewBackend::DocumentView)
                    .into()
            },
        ];
        for view in unified {
            let mut app = session(view);
            let changes = pane(&app, "Changes");
            assert_eq!(
                changes.description.as_deref(),
                Some("Removed line 2. Added lines 2, 4 to 5")
            );
            assert_eq!(
                lines(changes)[..4],
                [
                    (Some("1"), "one"),
                    (Some("2 -"), "two"),
                    (Some("2 +"), "TWO"),
                    (Some("3"), "three"),
                ]
            );
            next(&mut app);
            let changes = pane(&app, "Changes").description.as_deref();
            assert_eq!(changes, Some("Removed line 2. Added line 2"));
        }

        let app = session(|_| diff(false).mode(DiffViewMode::Split).into());
        let original = pane(&app, "Original");
        assert_eq!(original.description.as_deref(), Some("Removed line 2"));
        assert_eq!(lines(original)[3], (None, ""));
        let modified = pane(&app, "Modified").description.as_deref();
        assert_eq!(modified, Some("Added lines 2, 4 to 5"));
    }

    #[test]
    fn a_wrapped_diff_line_is_numbered_once() {
        let app = session(|_| {
            DiffView::new()
                .before("")
                .after("a long line that needs more than one row to fit in this narrow terminal")
                .mode(DiffViewMode::Unified)
                .backend(DiffViewBackend::DocumentView)
                .wrap(true)
                .into()
        });
        let rows = lines(pane(&app, "Changes"));
        let added = rows.iter().position(|row| row.0 == Some("1 +")).unwrap();
        assert!(rows[added].1.starts_with("a long"), "{rows:?}");
        assert_eq!(rows[added + 1].0, None);
    }

    #[test]
    fn a_sensitive_diff_withholds_the_text_of_its_panes() {
        let app = session(|_| Element::from(diff(false)).sensitive_value(true));
        for node in app.snapshot().semantics.nodes() {
            assert!(node.text.is_none());
            assert!(node.value.as_ref().is_none_or(|value| value.text.is_none()));
        }
    }
}
