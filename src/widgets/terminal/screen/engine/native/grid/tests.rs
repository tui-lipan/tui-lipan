use super::super::super::TrackedPoint;
use super::*;

fn resize(grid: &mut Grid, cols: u16, points: &[TrackedPoint]) -> ResizeOutcome {
    grid.resize(
        &ResizeRequest {
            rows: grid.rows as u16,
            cols,
            prompt: None,
            track: Some(points),
        },
        false,
    )
}

#[test]
fn archived_rows_preserve_sparse_edits_and_styles_after_the_base_is_evicted() {
    let mut grid = Grid::new(1, 20, 7);
    let mut expected = VecDeque::new();
    let first = Rc::new(Style {
        combining: vec!['\u{301}'],
        ..Style::default()
    });
    let second = Rc::new(Style {
        link: Some(Rc::from("https://example.test/")),
        ..Style::default()
    });
    for i in 0..30 {
        let line = grid.line_mut(0);
        for (cell, c) in line.iter_mut().zip(format!("job {i:02} done").chars()) {
            cell.c = c;
        }
        line[8].style = Some(if i < 15 {
            first.clone()
        } else {
            second.clone()
        });
        expected.push_back(line.to_vec());
        if expected.len() > 7 {
            expected.pop_front();
        }
        assert_eq!(
            grid.scroll_up(0, 1, 1, &Cell::default()),
            usize::from(i >= 7)
        );
        for (y, row) in expected.iter().enumerate() {
            assert_eq!(grid.row(y).as_ref(), row);
        }
    }
    grid.offset = 5;
    let result = resize(&mut grid, 11, &[]);
    assert_eq!(result.evicted, 0);
    assert_eq!(grid.offset, 5);
    for (y, row) in expected.iter().enumerate() {
        assert_eq!(grid.row(y).as_ref(), &row[..11]);
    }
    grid.resize(
        &ResizeRequest {
            rows: 4,
            cols: 11,
            prompt: None,
            track: None,
        },
        false,
    );
    assert_eq!((grid.offset, grid.y), (2, 3));
    for (y, row) in expected.iter().enumerate() {
        assert_eq!(grid.row(y).as_ref(), &row[..11]);
    }
}

#[test]
fn wrapped_wide_glyph_and_points_survive_reflow_across_history_boundary() {
    let mut grid = Grid::new(2, 8, 2);
    for (cell, c) in grid.line_mut(0).iter_mut().zip("abc京 d".chars()) {
        cell.c = c;
    }
    grid.line_mut(0)[3].flags = CellAttrs::WIDE_CHAR.bits();
    grid.line_mut(0)[4].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
    grid.y = 1;
    let point = TrackedPoint {
        absolute_line: 0,
        column: 3,
        alt_screen: false,
    };
    let result = resize(&mut grid, 4, &[point, point]);
    assert_eq!(result.relocated, Some(vec![Some((1, 0)); 2]));
    assert_eq!(grid.history_size(), 1);
    assert!(grid.wrapped(0));
    assert_eq!(
        grid.row(0)[3].flags,
        CellAttrs::LEADING_WIDE_CHAR_SPACER.bits()
    );
    assert_eq!(grid.line(0)[0].c, '京');
    let result = resize(
        &mut grid,
        8,
        &[TrackedPoint {
            absolute_line: 1,
            column: 0,
            ..point
        }],
    );
    assert_eq!(result.relocated, Some(vec![Some((0, 3))]));
    assert_eq!(grid.history_size(), 0);
    assert_eq!(grid.line(0)[3].c, '京');
    assert_eq!(grid.line(0)[5].c, 'd');
}

#[test]
fn shrinking_full_history_retains_the_newest_wrapped_text() {
    let mut grid = Grid::new(1, 10, 4);
    for digit in '1'..='7' {
        let line = grid.line_mut(0);
        for (cell, ch) in line.iter_mut().zip("job   end".chars()) {
            cell.c = ch;
        }
        line[3].c = digit;
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    let text = |grid: &Grid, y| grid.row(y).iter().map(|c| c.c).collect::<String>();
    assert_eq!(resize(&mut grid, 5, &[]).evicted, 4);
    assert_eq!(grid.history_size(), 4);
    assert_eq!(text(&grid, 0), "job6 ");
    assert_eq!(text(&grid, 1), " end ");
    assert!(grid.wrapped(0));
    assert!(!grid.wrapped(1));
    assert_eq!(resize(&mut grid, 10, &[]).evicted, 0);
    assert_eq!(grid.history_size(), 2);
    assert_eq!(text(&grid, 0), "job6  end ");
    assert_eq!(text(&grid, 1), "job7  end ");
}

#[test]
fn pending_cursor_follows_wide_glyph_and_narrow_alt_keeps_a_replacement() {
    let mut grid = Grid::new(1, 5, 2);
    for (cell, c) in grid.line_mut(0).iter_mut().zip("abc京 ".chars()) {
        cell.c = c;
    }
    grid.line_mut(0)[3].flags = CellAttrs::WIDE_CHAR.bits();
    grid.line_mut(0)[4].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
    grid.x = 4;
    grid.pending_wrap = true;
    resize(&mut grid, 4, &[]);
    assert_eq!((grid.x, grid.pending_wrap), (2, false));
    assert_eq!(grid.line(0)[0].c, '京');
    resize(&mut grid, 5, &[]);
    assert_eq!((grid.x, grid.pending_wrap), (4, true));

    let mut alt = Grid::new(1, 2, 0);
    alt.line_mut(0).clone_from_slice(&grid.line(0)[3..]);
    alt.resize(
        &ResizeRequest {
            rows: 1,
            cols: 1,
            prompt: None,
            track: None,
        },
        true,
    );
    assert_eq!(alt.line(0)[0].c, char::REPLACEMENT_CHARACTER);
    assert_eq!(alt.line(0)[0].flags, 0);
}
