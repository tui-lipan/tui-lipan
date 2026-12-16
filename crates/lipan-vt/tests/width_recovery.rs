use lipan_vt::{CellAttrs, Terminal};

#[test]
fn narrow_reflow_uses_spare_rows_before_scrolling_the_cursor() {
    for history in [0, 10] {
        let mut term = Terminal::new(3, 8, history);
        term.feed(b"abcdef\r");
        term.resize(3, 4);
        term.feed(b"Z");
        assert_eq!(term.text(), "Zbcd\nef\n");
        assert!(term.row(0).unwrap().wrapped());
        assert_eq!(term.history_size(), 0);
        term.resize(3, 8);
        assert_eq!(term.text(), "Zbcdef\n\n");
    }
}

#[test]
fn reflow_preserves_content_below_the_cursor() {
    let mut term = Terminal::new(3, 8, 10);
    term.feed(b"abcdef\r\nmid\r\nend\x1b[H");
    term.resize(3, 4);
    assert_eq!(term.text(), "abcd\nef\nmid\nend");
}

fn check_narrow(
    prefix: &str,
    rows: u16,
    cols: u16,
    history: usize,
    expected: &str,
    at: (usize, usize),
) {
    let input = format!("\x1b[?2027h{prefix}⚡\u{fe0e}");
    for read in [input.len(), 1] {
        let mut term = Terminal::new(rows, cols, history);
        for bytes in input.as_bytes().chunks(read) {
            term.feed(bytes);
        }
        assert_eq!(term.text(), expected, "{prefix:?} read {read}");
        let cursor = term.cursor();
        assert_eq!((cursor.row, cursor.column), at);
        for y in 0..term.total_lines() {
            let row = term.row(y).unwrap();
            assert!(!row.wrapped());
            assert!(row.cells().iter().all(|cell| {
                !cell
                    .attributes()
                    .intersects(CellAttrs::WIDE_CHAR | CellAttrs::SPACERS)
            }));
        }
        term.feed(b"!");
        if at.1 + 1 == usize::from(cols) && !prefix.contains("?7l") {
            assert_eq!(term.cursor().column, 1);
        }
    }
}

#[test]
fn vs15_at_the_margin_avoids_a_scroll_or_overwrite() {
    check_narrow("abc", 1, 4, 0, "abc⚡\u{fe0e}", (0, 3));
    // A wrap below the scrolling region stays on the last row,
    // where it can cut a wide pair already occupying the margin.
    check_narrow(
        "\x1b[1;2r\x1b[3;1Hab木\x1b[4G",
        3,
        4,
        0,
        "\n\nab ⚡\u{fe0e}",
        (2, 3),
    );
    check_narrow("old\r\nabc", 1, 4, 1, "old\nabc⚡\u{fe0e}", (0, 3));
    check_narrow(
        "abc\r\nnext\x1b[1;4H",
        2,
        4,
        2,
        "abc⚡\u{fe0e}\nnext",
        (0, 3),
    );
}

#[test]
fn vs15_replaces_a_marked_glyph_with_wrapping_disabled() {
    check_narrow("\x1b[?7labcd\u{301}", 1, 4, 0, "abc⚡\u{fe0e}", (0, 3));
}

#[test]
fn vs15_occupies_one_column_in_insert_and_overwrite_modes() {
    check_narrow("abcdefgh\r\x1b[4h", 1, 8, 0, "⚡\u{fe0e}abcdefg", (0, 1));
    check_narrow("abcdefgh\r", 1, 8, 0, "⚡\u{fe0e}bcdefgh", (0, 1));
}

#[test]
fn vs15_rewinds_only_the_scrolled_region_and_keeps_the_original_pen() {
    let mut term = Terminal::new(4, 4, 0);
    term.feed("\x1b[?2027hhead\r\nmid\r\nabc\r\ntail\x1b[2;3r\x1b[3;4H\x1b[31m⚡".as_bytes());
    assert_eq!(term.text(), "head\nabc\n⚡\ntail");
    term.take_damage();
    term.feed("\x1b[32m\u{fe0e}".as_bytes());
    assert_eq!(term.text(), "head\nmid\nabc⚡\u{fe0e}\ntail");
    assert_eq!(
        term.row(2).unwrap().cells()[3].foreground(),
        lipan_vt::CellColor::Named(lipan_vt::NamedColor::Red)
    );
    assert_ne!(term.take_damage(), lipan_vt::TerminalDamage::None);
    term.feed(b"!");
    assert_eq!(
        term.row(2).unwrap().cells()[0].foreground(),
        lipan_vt::CellColor::Named(lipan_vt::NamedColor::Green)
    );
}

#[test]
fn later_edits_cannot_revive_displaced_text() {
    let mut term = Terminal::new(1, 4, 0);
    term.feed("\x1b[?2027habc⚡".as_bytes());
    term.feed("\x1b[2J\x1b[H\u{fe0e}".as_bytes());
    assert_eq!(term.text(), "");
}
