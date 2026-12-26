use tui_lipan::TestBackend;
use tui_lipan::automation::{
    AutomationOptions, AutomationSession, AutomationStep, SemanticLive, SemanticRole,
};
use tui_lipan::host::{PixelSize, PresentOutcome};

use super::*;

fn ferry() -> NightFerry {
    NightFerry {
        chart: Chart::new(),
    }
}

fn viewport(w: u16, h: u16) -> Rect {
    Rect {
        w,
        h,
        ..Rect::default()
    }
}

fn press(backend: &mut TestBackend<NightFerry>, ch: char) {
    backend
        .send_key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE))
        .unwrap();
}

#[test]
fn sail_the_entire_route_in_a_small_viewport_then_replay() {
    let mut backend = TestBackend::new_with_viewport(ferry(), viewport(32, 10));
    backend.render();
    // Pass west of the middle island, then follow the south channel.
    for (key, count) in [
        ('d', 13),
        ('w', 9),
        ('d', 10),
        ('s', 14),
        ('d', 11),
        ('s', 3),
    ] {
        for _ in 0..count {
            press(&mut backend, key);
        }
    }
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("Dock at the tower"), "{frame}");
    for (key, count) in [('d', 3), ('w', 12), ('d', 7)] {
        for _ in 0..count {
            press(&mut backend, key);
        }
    }
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("Home safe!"), "{frame}");
    assert!(frame.contains("*--[*]--*"), "{frame}");
    press(&mut backend, 'r');
    assert_eq!(backend.state().voyage.boat, START);
    assert!(backend.capture_frame().plain_text().contains("0/3"));
}

#[test]
fn timer_respects_pause_restart_and_calm_even_with_a_pending_wakeup() {
    let mut backend = TestBackend::new_with_viewport(ferry(), viewport(40, 12));
    backend.render();
    press(&mut backend, 'd');
    backend.advance(Duration::from_millis(100));
    backend.pump().unwrap();
    press(&mut backend, 'p');
    press(&mut backend, 'd');
    backend.advance(Duration::from_secs(2));
    backend.pump().unwrap();
    assert_eq!(backend.state().voyage.boat, Point::new(10, 16));
    assert_eq!(backend.state().voyage.ticks, 0);
    press(&mut backend, 'p');
    backend.advance(Duration::from_millis(100));
    backend.pump().unwrap();
    assert_eq!(backend.state().voyage.ticks, 1);
    backend.advance(Duration::from_millis(800));
    backend.pump().unwrap();
    assert!(backend.capture_frame().plain_text().contains("89s"));
    press(&mut backend, 'r');
    press(&mut backend, 'm');
    press(&mut backend, 'w');
    let calm = backend.capture_frame();
    backend.advance(Duration::from_secs(2));
    backend.pump().unwrap();
    assert_eq!(backend.capture_frame(), calm);
    press(&mut backend, 'm');
    backend.state_mut().voyage.ticks = FOG_TICK - 1;
    backend.advance(STEP);
    backend.pump().unwrap();
    assert!(backend.capture_frame().plain_text().contains("Lost in fog"));
    press(&mut backend, 'd');
    assert_eq!(backend.state().voyage.boat, Point::new(8, 15));
}

#[test]
fn resize_and_focus_loss_pause_and_preserve_the_hosted_board() {
    let mut backend = TestBackend::new_with_viewport(ferry(), viewport(110, 40));
    backend.render();
    backend
        .send_key(KeyEvent::new(KeyCode::Right, KeyMods::NONE))
        .unwrap();
    backend.set_viewport(viewport(24, 8));
    backend.render();
    assert!(backend.capture_frame().plain_text().contains("32x10"));
    backend.set_viewport(viewport(80, 24));
    backend.render();
    assert!(backend.capture_frame().plain_text().contains("Paused"));
    press(&mut backend, 'p');
    backend.set_window_focused(false).unwrap();
    assert_eq!(backend.state().voyage.boat, Point::new(10, 16));
    let expected = backend.capture_frame().to_fixed_grid_lines();
    assert!(expected.iter().any(|line| line.contains("Paused")));
    assert!(expected.iter().any(|line| line.contains(r"\===/")));
    assert!(backend.present(
        PixelSize {
            width: 9,
            height: 18
        },
        |frame| {
            let cells = &frame.surfaces[0].cells;
            for row in 0..cells.height() {
                let text: String = cells.row(row).map(|c| c.symbol().to_owned()).collect();
                assert_eq!(text, expected[usize::from(row)]);
            }
            PresentOutcome::Presented
        }
    ));
}

#[test]
fn semantic_chart_and_live_status_track_movement_and_collisions() {
    let mut session = AutomationSession::new(ferry(), AutomationOptions::default()).unwrap();
    session
        .execute_all(
            (0..4).map(|_| AutomationStep::key(KeyEvent::new(KeyCode::Left, KeyMods::NONE))),
        )
        .unwrap();
    let tree = &session.snapshot().semantics;
    let chart = tree
        .nodes()
        .find(|node| node.role == SemanticRole::Image)
        .unwrap();
    assert!(chart.name.as_deref().unwrap().contains("column 2, row 16"));
    assert!(tree.nodes().any(|node| {
        node.live == SemanticLive::Polite
            && node
                .name
                .as_deref()
                .is_some_and(|s| s.contains("Blocked") && s.contains("12E"))
    }));
}

#[test]
fn floating_light_clip_advances_through_variable_frame_durations() {
    let mut backend = TestBackend::new_with_viewport(ferry(), viewport(64, 12));
    backend.render();
    // First move starts the clock while keeping only the western light (26, 16) in view.
    press(&mut backend, 'd');

    let buoy_row = |backend: &mut TestBackend<NightFerry>| {
        let lines = backend.capture_frame().to_fixed_grid_lines();
        lines[1..lines.len() - 2]
            .iter()
            .find(|line| line.contains('*'))
            .expect("western light visible on chart")
            .clone()
    };

    // Light at y=16 starts at phase 3200ms (800ms into the 1200ms clip): quiet '*' for 2 ticks.
    assert!(!buoy_row(&mut backend).contains('+'));
    assert!(!buoy_row(&mut backend).contains('-'));

    // After 2 ticks (400ms), wraps to frame 0 ('- * -') for 2 ticks.
    backend.advance(STEP * 2);
    backend.pump().unwrap();
    let flare = buoy_row(&mut backend);
    assert!(flare.contains('-'), "{flare}");

    // After 2 more ticks (400ms), switches to frame 1 ('+*+') for 1 tick.
    backend.advance(STEP * 2);
    backend.pump().unwrap();
    let pulse = buoy_row(&mut backend);
    assert!(pulse.contains("+*+"), "{pulse}");

    // After 1 more tick (200ms), returns to frame 2 (quiet '*').
    backend.advance(STEP);
    backend.pump().unwrap();
    let quiet = buoy_row(&mut backend);
    assert!(!quiet.contains('+') && !quiet.contains('-'), "{quiet}");
}
