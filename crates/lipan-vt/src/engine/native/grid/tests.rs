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
        combining: smallvec::smallvec!['\u{301}'],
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
    grid.offset = 4;
    let point = TrackedPoint {
        absolute_line: 1,
        column: 7,
        alt_screen: false,
    };
    let result = resize(
        &mut grid,
        5,
        &[
            point,
            TrackedPoint {
                absolute_line: 2,
                ..point
            },
        ],
    );
    assert_eq!(result.evicted, 4);
    assert_eq!(result.relocated, Some(vec![None, Some((1, 2))]));
    assert_eq!(grid.offset, 4);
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
fn reflowing_a_long_tail_keeps_scrollback_anchored_through_evictions() {
    let mut grid = Grid::new(1, 10, 8);
    // The widest row replaces the oldest slot in a full history ring.
    for text in ["old", "a", "b", "c", "d", "e", "f", "g", "0123456789"] {
        grid.save_ascii(text, &[], false);
    }
    // The top of the viewport is on d. Only the last line needs to
    // wrap, but its extra rows displace a and b from the front.
    grid.offset = 5;
    let point = TrackedPoint {
        absolute_line: 6,
        column: 0,
        alt_screen: false,
    };
    let result = resize(&mut grid, 4, &[point]);
    assert_eq!(result.evicted, 2);
    assert_eq!(result.relocated, Some(vec![Some((4, 0))]));
    assert_eq!(grid.offset, 7);
    assert_eq!(grid.row(1)[0].c, 'd');
    assert_eq!(grid.row(7)[0].c, '8');

    // A second narrowing must still see the wrapped rows after the
    // unchanged prefix has moved, and clamp to d when c falls off.
    assert_eq!(resize(&mut grid, 3, &[]).evicted, 1);
    assert_eq!(grid.offset, 8);
    assert_eq!(grid.row(0)[0].c, 'd');
    assert_eq!(grid.row(7)[0].c, '9');
    assert_eq!(resize(&mut grid, 10, &[]).evicted, 0);
    assert_eq!(grid.offset, 5);
    assert_eq!(grid.row(4)[9].c, '9');
}

#[test]
fn eviction_counts_include_wide_padding_above_the_retained_window() {
    // At width five the second half of 京 crosses the split. Although
    // the line has ten columns, it takes three rows, not two.
    let mut grid = Grid::new(1, 10, 8);
    for i in 0..8 {
        let line = grid.line_mut(0);
        for (cell, ch) in line.iter_mut().zip("abcd京 efgh".chars()) {
            cell.c = ch;
        }
        line[0].c = char::from(b'A' + i);
        line[4].flags = CellAttrs::WIDE_CHAR.bits();
        line[5].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    let result = resize(&mut grid, 5, &[]);
    assert_eq!(result.evicted, 16);
    assert_eq!(grid.row(0)[0].c, '京');
    assert_eq!(grid.row(2)[0].c, 'G');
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

#[test]
fn styled_log_round_trip_keeps_spans_and_shares_split_rows() {
    let mut grid = Grid::new(1, 30, 100);
    let green = Rc::new(Style::default());
    let cyan = Rc::new(Style {
        combining: smallvec::smallvec!['\u{301}'],
        ..Style::default()
    });
    let mut expected = Vec::new();
    for i in 0..40 {
        let line = grid.line_mut(0);
        for (cell, c) in line
            .iter_mut()
            .zip(format!("✓ task {i:02} pane::updates xxxx").chars())
        {
            cell.c = c;
        }
        line[0].style = Some(green.clone());
        for cell in &mut line[11..24] {
            cell.style = Some(cyan.clone());
        }
        expected.push(line.to_vec());
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    let full = |grid: &Grid| {
        grid.history
            .iter()
            .filter(|row| matches!(row.data, Content::Full(_)))
            .count()
    };

    resize(&mut grid, 21, &[]);
    assert_eq!(grid.history_size(), 80);
    for (i, row) in expected.iter().enumerate() {
        assert!(grid.wrapped(2 * i));
        assert_eq!(grid.row(2 * i).as_ref(), &row[..21]);
        assert_eq!(&grid.row(2 * i + 1)[..9], &row[21..]);
    }
    assert!(full(&grid) <= 4, "split rows should share bases");

    resize(&mut grid, 30, &[]);
    assert_eq!(grid.history_size(), 40);
    for (i, row) in expected.iter().enumerate() {
        assert!(!grid.wrapped(i));
        assert_eq!(grid.row(i).as_ref(), row.as_slice());
    }
    assert!(full(&grid) <= 4, "joined rows should share bases");
}

#[test]
fn styled_wide_glyph_moves_past_the_split_and_rejoins_without_anchors() {
    let mut grid = Grid::new(1, 6, 10);
    let style = Rc::new(Style::default());
    let line = grid.line_mut(0);
    for (cell, c) in line.iter_mut().zip("ab京 cd".chars()) {
        cell.c = c;
    }
    line[2].flags = CellAttrs::WIDE_CHAR.bits();
    line[3].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
    for cell in &mut line[2..4] {
        cell.style = Some(style.clone());
    }
    let original = line.to_vec();
    grid.scroll_up(0, 1, 1, &Cell::default());

    resize(&mut grid, 3, &[]);
    assert_eq!(grid.history_size(), 3);
    assert!(grid.wrapped(0));
    assert_eq!(
        grid.row(0)[2].flags,
        CellAttrs::LEADING_WIDE_CHAR_SPACER.bits()
    );
    assert_eq!(grid.row(1).as_ref(), &original[2..5]);
    assert_eq!(grid.row(2)[0].c, 'd');
    assert!(!grid.wrapped(2));

    resize(&mut grid, 6, &[]);
    assert_eq!(grid.history_size(), 1);
    assert_eq!(grid.row(0).as_ref(), original.as_slice());
}

#[test]
fn multibyte_edits_and_splits_round_trip_through_shared_rows() {
    let mut grid = Grid::new(1, 14, 1000);
    // One to four UTF-8 bytes, so patch edits change the byte length.
    let marks = ['a', 'é', '✓', '𝄞'];
    let mut expected = Vec::new();
    for i in 0..32 {
        let text = format!(
            "{}{} row {i:02} {}k",
            marks[(i + 3) % 4],
            marks[(i / 4 + 3) % 4],
            marks[(i / 2 + 3) % 4]
        );
        let line = grid.line_mut(0);
        for (cell, c) in line.iter_mut().zip(text.chars()) {
            cell.c = c;
        }
        expected.push(line.to_vec());
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    let logical = |grid: &Grid| {
        let mut lines = vec![Vec::new()];
        for y in 0..grid.history_size() {
            lines
                .last_mut()
                .unwrap()
                .extend(grid.row(y).iter().cloned());
            if !grid.wrapped(y) {
                lines.push(Vec::new());
            }
        }
        lines.pop();
        for line in &mut lines {
            line.truncate(used_columns(line));
        }
        lines
    };
    let trimmed: Vec<_> = expected
        .iter()
        .map(|row| row[..used_columns(row)].to_vec())
        .collect();
    let full = |grid: &Grid| {
        grid.history
            .iter()
            .filter(|row| matches!(row.data, Content::Full(_)))
            .count()
    };

    for cols in [5, 7, 3, 9, 4, 14] {
        resize(&mut grid, cols, &[]);
        assert_eq!(logical(&grid), trimmed, "{cols} columns");
    }
    for (y, row) in expected.iter().enumerate() {
        assert_eq!(grid.row(y).as_ref(), row.as_slice());
    }
    assert!(full(&grid) <= 4, "joined rows should share bases");
}

#[test]
fn wide_rows_sharing_a_base_keep_used_columns_when_edits_reach_a_split_edge() {
    let mut grid = Grid::new(1, 7, 1000);
    let mut expected = Vec::new();
    for i in 0..30 {
        // A blank or a letter after the glyphs ends the first narrow row.
        let gap = if i % 3 == 1 { ' ' } else { 'x' };
        let line = grid.line_mut(0);
        for (cell, c) in line.iter_mut().zip(format!("京 都 {gap}{i:>2}").chars()) {
            cell.c = c;
        }
        for x in [0, 2] {
            line[x].flags = CellAttrs::WIDE_CHAR.bits();
            line[x + 1].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
        }
        expected.push(line.to_vec());
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    let check = |grid: &Grid, cols: usize| {
        let mut lines = vec![Vec::new()];
        for y in 0..grid.history_size() {
            let row = grid.row(y);
            assert_eq!(
                usize::from(grid.history[y].used),
                used_columns(&row),
                "{cols} columns, row {y}"
            );
            let keep = if grid.wrapped(y)
                && row[cols - 1].flags == CellAttrs::LEADING_WIDE_CHAR_SPACER.bits()
            {
                cols - 1
            } else {
                cols
            };
            lines
                .last_mut()
                .unwrap()
                .extend(row[..keep].iter().cloned());
            if !grid.wrapped(y) {
                lines.push(Vec::new());
            }
        }
        lines.pop();
        for line in &mut lines {
            line.truncate(used_columns(line));
        }
        let trimmed: Vec<_> = expected
            .iter()
            .map(|row| row[..used_columns(row)].to_vec())
            .collect();
        assert_eq!(lines, trimmed, "{cols} columns");
    };

    for cols in [5, 3, 4, 6, 7] {
        resize(&mut grid, cols as u16, &[]);
        check(&grid, cols);
    }
    for (y, row) in expected.iter().enumerate() {
        assert_eq!(grid.row(y).as_ref(), row.as_slice());
    }
    let full = grid
        .history
        .iter()
        .filter(|row| matches!(row.data, Content::Full(_)))
        .count();
    assert!(full <= 4, "rejoined rows should share bases, {full} full");
}

#[test]
fn dense_wide_text_needs_one_style_run_and_round_trips_at_odd_widths() {
    let mut grid = Grid::new(1, 128, 128);
    let style = Rc::new(Style::default());
    let line = grid.line_mut(0);
    for (i, pair) in line.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        pair[0].c = char::from_u32(0x4e00 + i as u32).unwrap();
        pair[0].flags = CellAttrs::WIDE_CHAR.bits();
        pair[1].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
        for cell in pair {
            cell.style = Some(style.clone());
        }
    }
    let expected = line.to_vec();
    grid.scroll_up(0, 1, 1, &Cell::default());
    let Content::Full(record) = &grid.history[0].data else {
        unreachable!()
    };
    assert_eq!(record.runs.len(), 1);
    for cols in [17, 5, 65, 128] {
        resize(&mut grid, cols, &[]);
        let mut actual = Vec::new();
        for y in 0..grid.history_size() {
            let row = grid.row(y);
            let used = usize::from(grid.history[y].used);
            if grid.wrapped(y) {
                assert_eq!(
                    row[used - 1].flags,
                    CellAttrs::LEADING_WIDE_CHAR_SPACER.bits()
                );
            }
            actual.extend_from_slice(&row[..used - usize::from(grid.wrapped(y))]);
        }
        assert_eq!(actual, expected);
    }
}

#[test]
fn edited_wide_cells_survive_archival_and_reflow() {
    let mut grid = Grid::new(1, 6, 32);
    let mut expected = Vec::new();
    for (lead, spacer) in [
        ('京', ' '),
        ('京', '\t'),
        ('京', ' '),
        ('#', ' '),
        ('1', ' '),
        ('京', '\t'),
    ] {
        let line = grid.line_mut(0);
        line[0].c = lead;
        line[0].flags = CellAttrs::WIDE_CHAR.bits();
        if lead == '1' {
            line[0].style = Some(Rc::new(Style {
                combining: smallvec::smallvec!['\u{fe0f}', '\u{20e3}'],
                ..Style::default()
            }));
        }
        line[1].c = spacer;
        line[1].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
        line[4].c = 'x';
        expected.push(line.to_vec());
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    resize(&mut grid, 3, &[]);
    resize(&mut grid, 6, &[]);
    for (y, row) in expected.iter().enumerate() {
        assert_eq!(grid.row(y).as_ref(), row);
        let mut text = String::new();
        let plain = grid.push_saved_text(y, &mut text, true, &mut Default::default());
        if row[0].c == '京' && row[1].c == ' ' {
            assert!(plain);
            assert_eq!(text, "京  x");
        } else {
            // A wide ASCII base (e.g. a keycap) or a tab over the
            // spacer still needs the cell path.
            assert!(!plain);
        }
    }
}

#[test]
fn rejoining_a_split_retains_only_the_surviving_suffix() {
    let mut grid = Grid::new(1, 8, 5);
    for text in ["discard", "àbcdefg", "éå", "ab cd ef", "üéßğxyz"] {
        let line = grid.line_mut(0);
        for (cell, ch) in line.iter_mut().zip(text.chars()) {
            cell.c = ch;
        }
        grid.scroll_up(0, 1, 1, &Cell::default());
    }
    let outcome = resize(&mut grid, 4, &[]);
    assert_eq!(outcome.evicted, 4);
    assert_eq!(grid.history_size(), 5);
    assert!(grid.wrapped(1));
    assert!(grid.wrapped(3));
    resize(&mut grid, 8, &[]);
    assert_eq!(grid.history_size(), 3);
    for (i, expected) in ["éå", "ab cd ef", "üéßğxyz"].iter().enumerate() {
        let text: String = grid.row(i).iter().map(|cell| cell.c).collect();
        assert_eq!(text.trim_end(), *expected);
        assert!(!grid.wrapped(i));
    }
}

#[test]
fn cached_line_erase_clears_mixed_style_and_flag_runs() {
    let mut grid = Grid::new(1, 16, 4);
    // Start with a cached blank row, matching scroll_up's recycled lines.
    grid.scroll_up(0, 1, 1, &Cell::default());
    let plain = Cell::default();
    let bold_only = Cell {
        flags: CellAttrs::BOLD.bits(),
        ..Cell::default()
    };
    let colored = Cell {
        style: Some(Rc::new(Style {
            fg: super::super::CellColor::Indexed(42),
            ..Style::default()
        })),
        ..Cell::default()
    };
    assert!(grid.print_cached(0, 0, b"hi", &plain));
    assert!(grid.print_cached(0, 2, b"BD", &bold_only));
    assert!(grid.print_cached(0, 5, b"fg  ", &colored));
    assert!(grid.print_cached(0, 9, b"   ", &plain));
    let before = grid.line(0).to_vec();

    grid.scroll_up(0, 1, 1, &Cell::default());
    // Archived row preserves styled trailing spaces but trims plain trailing spaces.
    assert_eq!(grid.history.back().unwrap().used, 9);
    assert_eq!(
        grid.row(grid.history_size() - 1).as_ref(),
        before.as_slice()
    );
    // Recycled live row is fully cleared across flags-only, styled and unstyled spans.
    assert!(grid.line(0).iter().all(|c| *c == Cell::default()));
}

#[test]
fn colored_row_edits_and_reflow_agree_before_and_after_a_read() {
    let pen = Cell {
        flags: CellAttrs::BOLD.bits(),
        style: Some(Rc::new(Style {
            fg: super::super::CellColor::Indexed(42),
            ..Style::default()
        })),
        ..Cell::default()
    };
    let text = b"CPU  [####################]  ";
    for read_first in [false, true] {
        let mut grid = Grid::new(2, 40, 4);
        for y in 0..2 {
            grid.erase_line(y, &Cell::default());
            assert!(grid.print_cached(y, 0, text, &pen));
            if read_first {
                assert_eq!(grid.line(y)[6].c, '#');
                assert_eq!(grid.line(y)[6].style, pen.style);
            }
            assert!(grid.print_cached(y, text.len(), b"99%", &Cell::default()));
        }
        // Overwrite one row before the next refresh and resize the other untouched.
        grid.line_mut(0)[7].c = '-';
        grid.y = 1;
        resize(&mut grid, 20, &[]);
        resize(&mut grid, 40, &[]);
        for y in 0..2 {
            let row = grid.row(y);
            let mut expected = text.to_vec();
            if y == 0 {
                expected[7] = b'-';
            }
            for (cell, byte) in row.iter().zip(expected) {
                assert_eq!(
                    *cell,
                    Cell {
                        c: char::from(byte),
                        ..pen.clone()
                    }
                );
            }
            assert_eq!(
                row[text.len()],
                Cell {
                    c: '9',
                    ..Cell::default()
                }
            );
        }
    }
}

#[test]
fn ascii_rows_survive_unicode_appends_and_reflow_with_or_without_a_read() {
    use crate::Terminal;

    let first = "a plain line wider than forty columns that wraps";
    let prefix = "a second line with ";

    // End the batch with a soft wrap followed by a partial ASCII line.
    let old = "old record\r\nother record\r\n".repeat(25);
    let batch = format!("{old}{first}\r\n{prefix}");
    for tail in ["déjà vu in Zürich", "日本語日本語"] {
        for read_first in [false, true] {
            let mut term = Terminal::new(4, 40, 4);
            term.feed(batch.as_bytes());
            if read_first {
                assert!(term.text().ends_with(prefix.trim_end()));
            }
            let (a, b) = tail.as_bytes().split_at(7);
            term.feed(a);
            if read_first {
                let row = term.row(term.history_size() + term.cursor().row).unwrap();
                assert_eq!(
                    row.cells()[prefix.len()].character(),
                    tail.chars().next().unwrap()
                );
            }
            term.feed(b);
            term.resize(4, 80);
            assert!(term.text().ends_with(&format!("{first}\n{prefix}{tail}")));
            term.feed(b"\r\n1\r\n2\r\n3\r\n4");
            assert!(
                term.text()
                    .ends_with(&format!("{first}\n{prefix}{tail}\n1\n2\n3\n4"))
            );
        }
    }
}

#[test]
fn batched_unicode_survives_cursor_motion_editing_and_reflow() {
    use crate::Terminal;

    let input = format!("{}café\r\n日本語\r\nélève\r\n", "old line\r\n".repeat(80));
    for (observed, read_first) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut term = Terminal::new(4, 12, 2);
        if observed {
            // A live viewport read makes the next batch expand in place.
            assert_eq!(term.row(0).unwrap().cells().len(), 12);
        }
        term.feed(input.as_bytes());
        if read_first {
            assert_eq!(term.text(), "old line\nold line\ncafé\n日本語\nélève\n");
        }
        // Paint the cursor on the leading cell, even before a row read.
        term.feed(b"\x1b[2;4H");
        assert_eq!(term.cursor().column, 2);
        // An edit on the second half must clear both halves of 本.
        term.feed(b"X\x1b[1;5H!");
        term.resize(4, 15);
        assert_eq!(term.text(), "old line\nold line\ncafé!\n日 X語\nélève\n");
        term.feed(b"\x1b[4;1H1\r\n2\r\n3");
        assert_eq!(term.text(), "café!\n日 X語\nélève\n1\n2\n3");
    }
}
