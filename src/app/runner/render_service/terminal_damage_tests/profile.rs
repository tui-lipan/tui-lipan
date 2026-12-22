//! Reuse live terminal planning, with an offscreen hosted patch and a full-draw oracle.
//! See docs/rendering/experiments/pane-damage.md for the measurement boundaries.

use super::super::row_damage::paint_plan;
use super::*;
use lipan_render::damage::changed_columns;
use std::hint::black_box;
use std::time::Instant;

const WIDTH: u16 = 120;
const HEIGHT: u16 = 32;

fn pane(setup: &str) -> Harness {
    build_at(
        PaneCfg {
            grid_rows: HEIGHT,
            second_terminal: true,
            side_by_side: true,
            hide_scrollbar: true,
            controlled_clock: true,
            ..PaneCfg::new()
        },
        setup.as_bytes(),
        Rect {
            x: 0,
            y: 0,
            w: 2 * WIDTH,
            h: HEIGHT,
        },
    )
}

// Measure batches to keep timer overhead out of the inner loop.
fn ns<T>(mut step: impl FnMut() -> T) -> u128 {
    const N: u128 = 1024;
    for _ in 0..64 {
        black_box(step());
    }
    let start = Instant::now();
    for _ in 0..N {
        black_box(step());
    }
    start.elapsed().as_nanos() / N
}

#[test]
#[ignore = "release profile, run alone with --nocapture"]
fn profile_live_pane_damage() {
    let line = |task| {
        format!("\x1b[32mok\x1b[0m task \x1b[36mtests::hosted::{task}\x1b[0m finished in 23 ms\r\n")
    };
    let log = (line("parse") + &line("paint")).repeat(32);
    let prompt = "$ a";
    let sparse = "\x1b[2;4HX\x1b[15;18HY\x1b[29;7HZ";
    println!("case,mode,painted,changed,comparisons,plan_ns,paint_ns,search_ns");
    for (case, setup, update) in [
        ("scroll", log.as_str(), line("parse").as_str()),
        ("sparse", prompt, sparse),
        ("rewrite", prompt, "\r$ a"),
        ("idle", prompt, ""),
    ] {
        let Harness {
            mut runner,
            screen,
            retained,
            ..
        } = pane(setup);
        if !update.is_empty() {
            screen.borrow_mut().process_bytes(update.as_bytes());
        }
        let refresh = runner.core.tree.refresh_live_terminals_detailed();
        let area = retained.area();
        let damage = PaintDamage::default();
        let plan = || runner.plan_live_damage(black_box(&refresh), &damage, area);
        let plan_ns = ns(plan);
        let mut oracle = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let (expected, caret) = full_paint(&runner, &mut oracle);
        let changed = changed_cells(&retained, &expected).len();
        if case == "idle" {
            assert_eq!(plan(), Err(DamageRejection::NothingMoved));
            assert_same(&retained, &expected, case);
            assert_eq!(runner.recorded_caret, caret);
            println!("{case},skip,0,0,0,{plan_ns},0,0");
            continue;
        }
        assert_eq!(changed == 0, case == "rewrite");
        let planned = plan().unwrap();
        assert!(planned.rows.is_empty() && !planned.areas.is_empty());
        // Hold the rows and number of tree walks fixed, widening each patch to
        // the pane edge to isolate the effect of skipping identical suffixes.
        let mut wide = planned.clone();
        for patch in &mut wide.areas {
            assert_eq!(patch.x, 0);
            patch.width = WIDTH;
        }
        for (mode, patches) in [("planned", planned), ("wide", wide)] {
            let mut scratch = Buffer::empty(area);
            let mut frame: RetainedFrame = retained.clone().into();
            let cursor = StdCell::new(None);
            let paint_ns = runner.with_render_context(&cursor, |ctx| {
                paint_plan(&mut scratch, ctx, Some(&mut frame), area, &patches).unwrap();
                assert_same(&frame, &expected, case);
                assert_eq!(cursor.get(), caret);
                ns(|| paint_plan(&mut scratch, ctx, None, area, &patches).unwrap())
            });
            let mut rows = Vec::new();
            for patch in &patches.areas {
                for y in patch.top()..patch.bottom() {
                    let start = retained.index_of(patch.x, y);
                    let range = start..start + usize::from(patch.width);
                    rows.push((
                        &retained.as_slice()[range.clone()],
                        &scratch.as_slice()[range],
                    ));
                }
            }
            let mut painted = 0;
            let mut comparisons = 0;
            for &(old, new) in &rows {
                painted += old.len();
                // lipan-render 0.1.2 scans from each edge through its first
                // mismatch, without visiting the interior or rechecking a singleton.
                let skipped =
                    changed_columns(old, new).map_or(0, |span| span.len().saturating_sub(2));
                comparisons += old.len() - skipped;
            }
            let search_ns = ns(|| {
                for &(old, new) in black_box(&rows) {
                    black_box(changed_columns(old, new));
                }
            });
            println!(
                "{case},{mode},{painted},{changed},{comparisons},{plan_ns},{paint_ns},{search_ns}"
            );
        }
    }
}
