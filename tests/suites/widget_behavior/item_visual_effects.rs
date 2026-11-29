use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{DraggableTabBarVariant, ShimmerEffect, TestBackend};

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
