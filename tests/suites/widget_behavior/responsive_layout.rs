use tui_lipan::core::event::{KeyMods, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{AutomationOptions, AutomationSession, AutomationStep, TestBackend, TextSource};

struct Scene(Element);

impl Component for Scene {
    type State = ();
    type Properties = ();
    type Message = ();
    fn create_state(&self, _: &()) {}
    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::render()
    }
}

fn resize(ui: &mut TestBackend<Scene>, width: u16) -> String {
    ui.set_viewport(Rect {
        x: 0,
        y: 0,
        w: width,
        h: 12,
    });
    ui.render();
    ui.capture_frame().plain_text()
}

fn rect(ui: &TestBackend<Scene>, key: &'static str) -> Rect {
    ui.rect_of_key(&key.into()).unwrap()
}

#[test]
fn grid_accounts_for_chrome_once_and_keeps_interactive_children_on_resize() {
    let grid = Grid::new()
        .auto_fit(5)
        .gap_x(1)
        .border(true)
        .padding((0, 1))
        .height(Length::Auto)
        .child(Button::filled("A").padding(0).key("a"))
        .child(Button::filled("B").padding(0).key("b"))
        .child(Button::filled("C").padding(0).key("c"));
    let mut ui = TestBackend::new(Scene(
        VStack::new()
            .child(grid)
            .child(Text::new("end").key("end"))
            .into(),
    ));
    resize(&mut ui, 21);
    assert!(ui.focus_key(&"b".into()));
    let wide = resize(&mut ui, 21);
    for (width, x, y, footer) in [(21, 8, 1, 3), (14, 2, 2, 5), (7, 2, 2, 5), (21, 8, 1, 3)] {
        let frame = resize(&mut ui, width);
        assert_eq!((rect(&ui, "b").x, rect(&ui, "b").y), (x, y), "{frame}");
        assert_eq!(rect(&ui, "end").y, footer, "{frame}");
        assert_eq!(ui.focused_key(), Some(&"b".into()));
        ui.send_mouse(MouseEvent {
            kind: MouseKind::Moved,
            x: x as u16,
            y: y as u16,
            mods: KeyMods::default(),
        })
        .unwrap();
        assert!(ui.hovered().is_some());
        assert_eq!(ui.hovered(), ui.focused());
        ui.send_mouse(MouseEvent {
            kind: MouseKind::Moved,
            x: 0,
            y: 0,
            mods: KeyMods::default(),
        })
        .unwrap();
        assert!(ui.hovered().is_none());
    }
    assert_eq!(resize(&mut ui, 21), wide);
}

#[test]
fn flow_recounts_evictions_and_removes_hidden_focus_targets() {
    let flow = Flow::new()
        .gap(1)
        .max_rows(1)
        .children((0..12).map(|i| Button::filled("x").padding(0).key(format!("item{i}"))));
    let mut ui = TestBackend::new(Scene(
        VStack::new()
            .child(flow)
            .child(Button::new("last").key("last"))
            .into(),
    ));
    let wide = resize(&mut ui, 30);
    assert!(ui.focus_key(&"item0".into()));
    let small = resize(&mut ui, 6);
    assert!(small.starts_with("x +11"), "{small}");
    assert!(ui.rect_of_key(&"item1".into()).is_none());
    ui.focus_next();
    assert_eq!(ui.focused_key(), Some(&"last".into()));
    assert!(resize(&mut ui, 1).starts_with('…'));
    assert_eq!(resize(&mut ui, 30), wide);
    assert!(ui.focus_key(&"item11".into()));
}

#[test]
fn flow_counts_only_omitted_children_and_measures_the_final_rows() {
    let flow = Flow::new()
        .max_rows(2)
        .gap(1)
        .row_gap(2)
        .justify(Justify::End)
        .children(["aa", "bb", "cc", "dd", "ee"].map(|s| Text::new(s).into()));
    let mut ui = TestBackend::new(Scene(
        VStack::new()
            .child(flow)
            .child(Text::new("after").key("after"))
            .into(),
    ));
    let frame = resize(&mut ui, 6);
    assert_eq!(frame.lines().nth(3).unwrap().trim(), "cc +2");
    assert_eq!(rect(&ui, "after").y, 4);
    assert_eq!(resize(&mut ui, 20).trim_end().lines().count(), 2);
}

#[test]
fn retained_live_labels_remeasure_wrapping_and_position_siblings() {
    let source = TextSource::new([Span::new("a")]);
    let mut ui = TestBackend::new(Scene(
        VStack::new()
            .child(
                Text::from_source_auto(source.clone())
                    .overflow(Overflow::Wrap)
                    .key("label"),
            )
            .child(Text::new("end").key("end"))
            .into(),
    ));
    resize(&mut ui, 5);
    assert_eq!(rect(&ui, "label").w, 1);
    source.set([Span::new("ab 界\nxyz")]);
    ui.dispatch(()).unwrap();
    ui.render();
    assert_eq!(rect(&ui, "label").w, 5);
    assert_eq!(rect(&ui, "end").y, 2);
    assert!(ui.capture_frame().plain_text().contains("xyz"));
    resize(&mut ui, 3);
    assert_eq!(rect(&ui, "end").y, 3);
    source.set([Span::new("b")]);
    ui.dispatch(()).unwrap();
    ui.render();
    assert_eq!(rect(&ui, "end").y, 1);
}

#[cfg(feature = "big-text")]
#[test]
fn plain_heading_recovers_art_and_height_after_tiny_allocation() {
    let mut ui = TestBackend::new(Scene(
        VStack::new()
            .child(BigText::new().text("ABC").plain_fallback().key("heading"))
            .child(Text::new("end").key("end"))
            .into(),
    ));
    let first = resize(&mut ui, 60);
    assert!(rect(&ui, "end").y > 1);
    assert!(resize(&mut ui, 4).starts_with("ABC"));
    assert_eq!(rect(&ui, "end").y, 1);
    assert!(resize(&mut ui, 2).starts_with("A…"));
    assert_eq!(resize(&mut ui, 60), first);
}

#[test]
fn flow_accessibility_follows_the_visible_count_on_resize() {
    let flow = Flow::new()
        .max_rows(1)
        .gap(1)
        .child(Text::new("one"))
        .child(Text::new("two"))
        .child(Text::new("three"));
    let mut session = AutomationSession::new(
        Scene(flow.into()),
        AutomationOptions::default().viewport(20, 2),
    )
    .unwrap();
    for (width, visible, absent) in [(6, "+2", "three"), (1, "+3", "one"), (20, "three", "+2")] {
        session.execute(AutomationStep::resize(width, 2)).unwrap();
        let snapshot = session.snapshot();
        assert!(
            snapshot
                .frame
                .plain_text()
                .contains(if width == 1 { "…" } else { visible })
        );
        let names = snapshot
            .semantics
            .nodes()
            .filter_map(|n| n.name.as_deref())
            .collect::<Vec<_>>();
        assert!(
            names.contains(&visible) && !names.contains(&absent),
            "{names:?}"
        );
    }
}

#[test]
fn auto_fit_repositions_collisions_and_clamps_spans_when_columns_disappear() {
    let grid = Grid::new()
        .uniform_columns(4)
        .auto_fit(4)
        .gap_x(1)
        .cell_span(
            0,
            0,
            1,
            2,
            Text::new("long").width(Length::Flex(1)).key("span"),
        )
        .cell(0, 1, Text::new("next").key("next"))
        .child(Text::new("last").key("last"));
    let mut ui = TestBackend::new(Scene(grid.into()));
    let initial = resize(&mut ui, 14);
    assert_eq!(rect(&ui, "span").w, 9);
    assert_eq!(rect(&ui, "next").x, 10);
    assert_eq!(rect(&ui, "last").y, 1);
    resize(&mut ui, 4);
    assert_eq!(rect(&ui, "span").w, 4);
    assert_eq!(rect(&ui, "next").y, 1);
    assert_eq!(rect(&ui, "last").y, 2);
    assert_eq!(resize(&mut ui, 14), initial);
}

#[test]
fn detached_drag_reports_editor_viewport_instead_of_track_height() {
    use std::{cell::RefCell, rc::Rc};
    use tui_lipan::core::event::MouseButton;
    let observed = Rc::new(RefCell::new(Vec::new()));
    let record = observed.clone();
    let area = TextArea::new(
        (0..40)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .height(Length::Flex(1))
    .border(false)
    .scrollbar(false)
    .on_scroll(Callback::new(move |event: tui_lipan::ScrollEvent| {
        record.borrow_mut().push((
            event.offset,
            event.metrics.visible,
            event.metrics.max_offset,
            event.source_line,
        ));
    }));
    let mut ui = TestBackend::new(Scene(
        HStack::new()
            .align(Align::Start)
            .child(area.key("area"))
            .child(
                Scrollbar::new("area")
                    .height(Length::Px(4))
                    .config(ScrollbarConfig::new().thumb('#')),
            )
            .into(),
    ));
    resize(&mut ui, 20);
    assert_eq!(ui.capture_frame().row(0)[19].symbol, "#");
    ui.send_mouse(MouseEvent {
        x: 19,
        y: 3,
        mods: KeyMods::default(),
        kind: MouseKind::Down(MouseButton::Left),
    })
    .unwrap();
    // A track seek jumps directly to its target without reporting intermediate rows.
    assert_eq!(*observed.borrow(), [(28, 12, 28, Some(28))]);
}

#[test]
fn explicit_cells_in_one_column_share_the_full_auto_fit_width() {
    let grid = Grid::new()
        .auto_fit(5)
        .gap_x(1)
        .cell(0, 0, Text::new("one").width(Length::Flex(1)).key("one"))
        .cell(1, 0, Text::new("two").width(Length::Flex(1)).key("two"));
    let mut ui = TestBackend::new(Scene(grid.into()));
    for width in [20, 6, 20] {
        let frame = resize(&mut ui, width);
        assert_eq!(rect(&ui, "one").w, width, "{frame}");
        assert_eq!(rect(&ui, "two").w, width, "{frame}");
    }
}

#[test]
fn replacing_a_mouse_region_delivers_each_move_once_to_the_current_handler() {
    use std::{cell::RefCell, rc::Rc};
    let hits = Rc::new(RefCell::new(Vec::new()));
    let region = |name| {
        let hits = hits.clone();
        MouseRegion::new()
            .on_mouse_move(Callback::new(move |_| hits.borrow_mut().push(name)))
            .child(Text::new("target"))
            .key("target")
    };
    let mut ui = TestBackend::new(Scene(region("before")));
    for (x, name) in [(0, "before"), (1, "after")] {
        ui.component_mut().0 = region(name);
        ui.render();
        ui.send_mouse(MouseEvent {
            x,
            y: 0,
            mods: KeyMods::NONE,
            kind: MouseKind::Moved,
        })
        .unwrap();
    }
    assert_eq!(*hits.borrow(), ["before", "after"]);
}
