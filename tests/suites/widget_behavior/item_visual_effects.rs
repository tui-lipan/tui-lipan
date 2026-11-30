use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{
    CellEffect, DraggableTabBarVariant, EffectCell, EffectContext, ShimmerEffect, TerminalColor,
    TestBackend,
};

#[test]
fn hovered_tab_scrolls_its_title_without_moving_neighbors_or_close_controls() {
    let mut backend = TestBackend::new(Mockup::new(|| {
        DraggableTabBar::new()
            .variant(DraggableTabBarVariant::FrameLine)
            .tab_max_width(Some(12))
            .hover_marquee(true)
            .close_on_hover_only(true)
            .close_symbol("×")
            .tabs([
                DraggableTab::new("abcdefghijklm-END").closeable(true),
                DraggableTab::new("1234567890123-TAIL").closeable(true),
                DraggableTab::new("OK"),
            ])
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 1,
    });
    backend.render();
    let line = |backend: &TestBackend<_>| backend.capture_frame().to_fixed_grid();
    let idle = line(&backend);
    let column = |line: &str, text: &str| line.find(text).map(|i| line[..i].chars().count());
    let hover = |backend: &mut TestBackend<_>, x: usize| {
        backend
            .send_mouse(tui_lipan::core::event::MouseEvent {
                x: x as u16,
                y: 0,
                kind: tui_lipan::core::event::MouseKind::Moved,
                mods: Default::default(),
            })
            .unwrap();
    };

    hover(&mut backend, column(&idle, "abc").unwrap());
    let first = line(&backend);
    assert!(first.contains("abc") && first.contains('…'));
    backend.advance(Duration::from_millis(1500));
    let scrolled = line(&backend);
    assert!(scrolled.contains("-END"), "{scrolled}");
    assert_eq!(column(&scrolled, "×"), column(&first, "×"));
    assert_eq!(column(&scrolled, "123"), column(&first, "123"));

    hover(&mut backend, column(&idle, "123").unwrap());
    let second = line(&backend);
    assert!(
        second.contains("123") && !second.contains("-END"),
        "{second}"
    );
    backend.advance(Duration::from_millis(1600));
    assert!(line(&backend).contains("-TAIL"));

    hover(&mut backend, 39);
    assert_eq!(line(&backend), idle);
}

#[test]
fn single_line_marquee_preserves_styled_graphemes_and_resets_when_disabled() {
    let active = std::rc::Rc::new(std::cell::Cell::new(true));
    let marquee = active.clone();
    let mut backend = TestBackend::new(Mockup::new(move || {
        Text::from_spans([
            Span::new("start界"),
            Span::new("e\u{301}END").fg(Color::Red),
        ])
        .overflow(Overflow::Ellipsis)
        .width(Length::Px(5))
        .height(Length::Px(1))
        .marquee(marquee.get())
        .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 5,
        h: 1,
    });
    backend.render();
    assert!(backend.capture_frame().plain_text().contains("star…"));
    backend.advance(Duration::from_millis(1000));
    let end = backend.capture_frame();
    assert!(end.plain_text().contains("e\u{301}END"));
    assert_eq!(end.cell(0, 0).fg, Color::Red);
    active.set(false);
    backend.render();
    assert!(backend.capture_frame().plain_text().contains("star…"));
}

#[test]
fn shimmer_effect_sweeps_left_to_right_on_background_only_and_rests_during_pause() {
    let shimmer = VisualEffect::from(
        ShimmerEffect::new(Color::White, 0.5)
            .band_width(0.25)
            .period(Duration::from_millis(1000))
            .pause(Duration::from_millis(500)),
    )
    .background_only();

    let mut backend = TestBackend::new(Mockup::new(move || {
        EffectScope::new()
            .effect(shimmer.clone())
            .child(
                Text::new("0123456789abcdefghij").style(
                    Style::new()
                        .fg(Color::Rgb(200, 200, 200))
                        .bg(Color::Rgb(20, 20, 20)),
                ),
            )
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    });
    backend.render();

    // At t = 0, band sits completely off the left edge -> untouched base bg.
    let f0 = backend.capture_frame();
    assert_eq!(f0.cell(0, 0).bg, Color::Rgb(20, 20, 20));
    assert_eq!(f0.cell(10, 0).bg, Color::Rgb(20, 20, 20));

    // At t = 250ms, wave is on the left side.
    backend.advance(Duration::from_millis(250));
    let f_early = backend.capture_frame();
    let Color::Rgb(early_left, _, _) = f_early.cell(4, 0).bg else {
        panic!("expected rgb bg");
    };
    let Color::Rgb(early_right, _, _) = f_early.cell(16, 0).bg else {
        panic!("expected rgb bg");
    };
    assert!(
        early_left > early_right,
        "early wave should brighten left ({early_left}) more than right ({early_right})"
    );
    // Background-only preserves text fg.
    assert_eq!(f_early.cell(4, 0).fg, Color::Rgb(200, 200, 200));

    // At t = 750ms, wave has moved to the right side.
    backend.advance(Duration::from_millis(500));
    let f_late = backend.capture_frame();
    let Color::Rgb(late_left, _, _) = f_late.cell(4, 0).bg else {
        panic!("expected rgb bg");
    };
    let Color::Rgb(late_right, _, _) = f_late.cell(16, 0).bg else {
        panic!("expected rgb bg");
    };
    assert!(
        late_right > late_left,
        "late wave should brighten right ({late_right}) more than left ({late_left})"
    );

    // At t = 1200ms (inside the 500ms pause), every cell returns to base bg.
    backend.advance(Duration::from_millis(450));
    let f_pause = backend.capture_frame();
    assert_eq!(f_pause.cell(4, 0).bg, Color::Rgb(20, 20, 20));
    assert_eq!(f_pause.cell(16, 0).bg, Color::Rgb(20, 20, 20));
}

#[test]
fn draggable_tab_effect_scopes_to_one_tab_and_animates() {
    let shimmer = VisualEffect::from(
        ShimmerEffect::new(Color::White, 0.5)
            .band_width(0.35)
            .period(Duration::from_millis(1000))
            .pause(Duration::ZERO),
    )
    .background_only();

    let mut backend = TestBackend::new(Mockup::new(move || {
        DraggableTabBar::new()
            .variant(DraggableTabBarVariant::FrameLine)
            .style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(210, 210, 210)),
            )
            .active_style(
                Style::new()
                    .bg(Color::Rgb(30, 30, 30))
                    .fg(Color::Rgb(230, 230, 230)),
            )
            .selected(0)
            .tabs([
                DraggableTab::new("Working tab").effect(shimmer.clone()),
                DraggableTab::new("Idle tab"),
            ])
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 1,
    });
    backend.render();

    // Advance to halfway through the sweep so the crest sits in the middle of tab 0.
    backend.advance(Duration::from_millis(500));
    let frame = backend.capture_frame();
    let line = frame.to_fixed_grid();
    let working_x = line.find("Working").expect("working tab rendered") as u16;
    let idle_x = line.find("Idle").expect("idle tab rendered") as u16;

    let Color::Rgb(work_r, _, _) = frame.cell(working_x + 3, 0).bg else {
        panic!("expected rgb bg on working tab");
    };
    assert!(
        work_r > 40,
        "working tab mid-sweep should be brightened above base 30, got {work_r}"
    );
    // Sibling tab is untouched.
    assert_eq!(frame.cell(idle_x + 2, 0).bg, Color::Rgb(20, 20, 20));
}

#[test]
fn tabs_item_effect_scopes_to_tagged_tab() {
    let tint = VisualEffect::tint(Color::Rgb(0, 120, 255), 0.5).background_only();

    let mut backend = TestBackend::new(Mockup::new(move || {
        Tabs::new()
            .style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(220, 220, 220)),
            )
            .active_style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(220, 220, 220)),
            )
            .selected(0)
            .tabs([Tab::new("Alpha"), Tab::new("Beta").effect(tint.clone())])
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 1,
    });
    backend.render();

    let frame = backend.capture_frame();
    let line = frame.to_fixed_grid();
    let alpha_x = line.find("Alpha").expect("Alpha") as u16;
    let beta_x = line.find("Beta").expect("Beta") as u16;

    assert_eq!(frame.cell(alpha_x, 0).bg, Color::Rgb(20, 20, 20));
    let Color::Rgb(_, _, beta_b) = frame.cell(beta_x, 0).bg else {
        panic!("expected rgb bg on Beta tab");
    };
    assert!(beta_b > 100, "Beta tab should be tinted blue, got {beta_b}");
    assert_eq!(frame.cell(beta_x, 0).fg, Color::Rgb(220, 220, 220));
}

#[test]
fn list_and_tree_item_effects_scope_to_tagged_rows() {
    let tint = VisualEffect::tint(Color::Rgb(0, 200, 100), 0.5).background_only();

    // Plain List
    let plain_tint = tint.clone();
    let mut plain = TestBackend::new(Mockup::new(move || {
        List::new()
            .style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(220, 220, 220)),
            )
            .selection_style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(220, 220, 220)),
            )
            .items([
                ListItem::new("First"),
                ListItem::new("Running").effect(plain_tint.clone()),
            ])
            .into()
    }));
    plain.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    });
    plain.render();
    let frame = plain.capture_frame();
    assert_eq!(frame.cell(2, 0).bg, Color::Rgb(20, 20, 20));
    let Color::Rgb(_, row1_g, _) = frame.cell(2, 1).bg else {
        panic!("expected rgb bg on list row 1");
    };
    assert!(row1_g > 80, "row 1 should be tinted green, got {row1_g}");

    // Composed List / TreeNode
    let tree_tint = tint;
    let mut tree = TestBackend::new(Mockup::new(move || {
        Tree::new(
            TreeNode::new("Root").expanded(true).children([
                TreeNode::new("Idle node"),
                TreeNode::new("Busy node")
                    .content(Text::new("Busy node"))
                    .effect(tree_tint.clone()),
            ]),
        )
        .style(
            Style::new()
                .bg(Color::Rgb(20, 20, 20))
                .fg(Color::Rgb(220, 220, 220)),
        )
        .selection_style(
            Style::new()
                .bg(Color::Rgb(20, 20, 20))
                .fg(Color::Rgb(220, 220, 220)),
        )
        .into()
    }));
    tree.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    });
    tree.render();
    let frame = tree.capture_frame();
    // Row 0 = Root, row 1 = Idle node, row 2 = Busy node
    assert_eq!(frame.cell(4, 1).bg, Color::Rgb(20, 20, 20));
    let Color::Rgb(_, tree_row2_g, _) = frame.cell(4, 2).bg else {
        panic!("expected rgb bg on tree row 2");
    };
    assert!(
        tree_row2_g > 80,
        "tree row 2 should be tinted green, got {tree_row2_g}"
    );
}

#[test]
fn table_row_effect_scopes_to_tagged_row() {
    let tint = VisualEffect::tint(Color::Rgb(240, 120, 0), 0.5).background_only();

    let mut backend = TestBackend::new(Mockup::new(move || {
        Table::new()
            .style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(220, 220, 220)),
            )
            .selection_style(
                Style::new()
                    .bg(Color::Rgb(20, 20, 20))
                    .fg(Color::Rgb(220, 220, 220)),
            )
            .row_style_full_width(true)
            .widths([ColumnWidth::Fixed(10), ColumnWidth::Fixed(14)])
            .header(TableRow::new(["Job", "Status"]))
            .rows([
                TableRow::new(["build", "ok"]),
                TableRow::new(["deploy", "running"]).effect(tint.clone()),
            ])
            .into()
    }));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 5,
    });
    backend.render();

    let frame = backend.capture_frame();
    // Row 0 = header, row 1 = "build", row 2 = "deploy"
    assert_eq!(frame.cell(1, 1).bg, Color::Rgb(20, 20, 20));
    let Color::Rgb(row2_r, _, _) = frame.cell(1, 2).bg else {
        panic!("expected rgb bg on table row 2");
    };
    assert!(
        row2_r > 100,
        "table row 2 should be tinted orange, got {row2_r}"
    );
    assert_eq!(frame.cell(1, 2).fg, Color::Rgb(220, 220, 220));
}

struct EffectToggle;

impl Component for EffectToggle {
    type Message = bool;
    type Properties = ();
    type State = bool;

    fn create_state(&self, _: &()) -> bool {
        false
    }

    fn update(&mut self, enabled: bool, ctx: &mut Context<Self>) -> Update {
        ctx.state = enabled;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut row = ListItem::new("Counter")
            .key("counter-row")
            .content(tui_lipan::child(|| RowCounter, ()));
        if ctx.state {
            row = row.effect(VisualEffect::shimmer(Color::White, 0.5));
        }
        List::new().items([row]).into()
    }
}

struct RowCounter;

impl Component for RowCounter {
    type Message = ();
    type Properties = ();
    type State = usize;

    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Button::new(format!("Count: {}", ctx.state))
            .on_click(ctx.link().callback(|_| ()))
            .key("counter-button")
    }
}

#[test]
fn toggling_item_effect_keeps_composed_row_state_and_focus() {
    let mut backend = TestBackend::new(EffectToggle);
    backend.render();
    assert!(backend.focus_key(&"counter-button".into()));
    backend
        .send_key(KeyEvent {
            code: KeyCode::Enter,
            mods: KeyMods::default(),
        })
        .unwrap();
    let focused = backend.focused().expect("counter button is focused");
    assert!(backend.capture_frame().to_fixed_grid().contains("Count: 1"));

    for enabled in [true, false] {
        backend.dispatch(enabled).unwrap();
        assert!(backend.capture_frame().to_fixed_grid().contains("Count: 1"));
        assert_eq!(backend.focused(), Some(focused));
    }
}

#[derive(Debug)]
struct ShowItemCoordinates;

impl CellEffect for ShowItemCoordinates {
    fn apply(&self, cell: &mut EffectCell, ctx: &EffectContext) {
        cell.bg = TerminalColor::Rgb(
            (ctx.x - ctx.bounds.x) as u8,
            (ctx.y - ctx.bounds.y) as u8,
            ctx.bounds.h as u8,
        );
    }
}

#[test]
fn scrolled_tab_keeps_its_offscreen_origin() {
    let bar = |offset| {
        let mut backend = TestBackend::new_with_viewport(
            Mockup::new(move || {
                DraggableTabBar::new()
                    .show_overflow_controls(false)
                    .scroll_offset(offset)
                    .tabs([
                        DraggableTab::new("0123456789").custom_effect(ShowItemCoordinates),
                        DraggableTab::new("Next tab"),
                    ])
                    .into()
            }),
            Rect {
                x: 0,
                y: 0,
                w: 9,
                h: 1,
            },
        );
        backend.render();
        backend.capture_frame()
    };

    let full = bar(0);
    let clipped = bar(5);
    assert_eq!(full.cell(5, 0).bg, Color::Rgb(5, 0, 1));
    assert_eq!(clipped.cell(0, 0).symbol, full.cell(5, 0).symbol);
    assert_eq!(clipped.cell(0, 0).bg, full.cell(5, 0).bg);
}

#[test]
fn truncated_list_effect_keeps_full_height_and_skips_scroll_indicator() {
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(|| {
            List::new()
                .show_scroll_indicators(true)
                .items([
                    ListItem::new("First line")
                        .lines((2..=8).map(|line| format!("Line {line}").into()))
                        .custom_effect(ShowItemCoordinates),
                    ListItem::new("Next"),
                    ListItem::new("Last"),
                ])
                .into()
        }),
        Rect {
            x: 0,
            y: 0,
            w: 24,
            h: 3,
        },
    );
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(0, 0).bg, Color::Rgb(0, 0, 8));
    assert_eq!(frame.cell(0, 1).bg, Color::Rgb(0, 1, 8));
    assert_ne!(frame.cell(0, 2).bg, Color::Rgb(0, 2, 8));
    assert!(
        frame
            .to_fixed_grid()
            .lines()
            .nth(2)
            .unwrap()
            .starts_with("↓ 2 more")
    );
}

#[test]
fn truncated_table_effect_keeps_full_height_and_skips_scroll_indicator() {
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(|| {
            Table::new()
                .show_scroll_indicators(true)
                .rows([
                    TableRow::new(["First"]),
                    TableRow::new(["Line 1\nLine 2\nLine 3"])
                        .height(3)
                        .custom_effect(ShowItemCoordinates),
                    TableRow::new(["Next"]),
                    TableRow::new(["Last"]),
                ])
                .into()
        }),
        Rect {
            x: 0,
            y: 0,
            w: 24,
            h: 4,
        },
    );
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.cell(0, 1).bg, Color::Rgb(0, 0, 3));
    assert_eq!(frame.cell(0, 2).bg, Color::Rgb(0, 1, 3));
    assert_eq!(frame.cell(0, 3).symbol, "↓");
    assert_eq!(frame.cell(0, 3).bg, Color::Reset);
}

#[derive(Debug)]
struct RevealBackdrop;

impl CellEffect for RevealBackdrop {
    fn apply(&self, _: &mut EffectCell, _: &EffectContext) {}

    fn uses_backdrop(&self) -> bool {
        true
    }

    fn apply_with_backdrop(&self, cell: &mut EffectCell, backdrop: &EffectCell, _: &EffectContext) {
        *cell = backdrop.clone();
    }
}

#[test]
fn item_backdrop_is_captured_only_for_composed_list_rows() {
    for (composed, expected) in [(false, "front"), (true, "behind")] {
        let mut backend = TestBackend::new(Mockup::new(move || {
            let mut item = ListItem::new("front").custom_effect(RevealBackdrop);
            if composed {
                item = item.content(Text::new("front"));
            }
            ZStack::new()
                .child(Text::new("behind"))
                .child(List::new().items([item]))
                .into()
        }));
        backend.render();
        assert!(
            backend
                .capture_frame()
                .to_fixed_grid()
                .starts_with(expected)
        );
    }
}
