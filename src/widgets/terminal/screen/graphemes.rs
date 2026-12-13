//! Mode 2027 (grapheme clustering) checks through the screen's public read path.

use super::*;

const CLUSTER_ENGINES: &[TerminalEngineKind] = &[
    #[cfg(feature = "terminal-ghostty")]
    TerminalEngineKind::Ghostty,
    #[cfg(feature = "terminal-native")]
    TerminalEngineKind::Native,
];

const CASES: &[(&str, &str)] = &[
    ("keycap-1", "1\u{fe0f}\u{20e3}"),
    ("keycap-hash", "#\u{fe0f}\u{20e3}"),
    ("vs16", "\u{2764}\u{fe0f}"),
    ("vs15", "\u{2764}\u{fe0e}"),
    ("flag", "🇯🇵"),
    ("lone-ri", "🇯"),
    ("family", "👨\u{200d}👩\u{200d}👧"),
    ("skin", "👍🏽"),
    // A text-presentation base with a skin tone: libghostty-vt 1.0.2 widens it like VS16.
    ("skin-text", "\u{261d}\u{1f3fb}"),
    ("accent", "e\u{301}"),
    ("hangul", "\u{1100}\u{1161}\u{11a8}"),
    ("cjk", "字"),
];

fn cells(screen: &mut TerminalScreen) -> Vec<(usize, usize, String, usize)> {
    let mut result = Vec::new();
    let _ = screen.try_for_each_logical_text_line(0, screen.total_text_lines(), |line| {
        for cell in line.cells {
            let start = line.start_position(cell.byte_start).unwrap();
            result.push((
                start.absolute_line,
                cell.column_start,
                line.text()[cell.byte_start..cell.byte_end].to_owned(),
                cell.column_end - cell.column_start,
            ));
        }
        ControlFlow::Continue(())
    });
    result
}

#[test]
fn grapheme_measurements() {
    let wrap_cursors = [
        [
            (0, 4),
            (0, 4),
            (0, 4),
            (0, 4),
            (1, 1),
            (0, 4),
            (2, 2),
            (1, 4),
            (1, 2),
            (0, 4),
            (1, 2),
            (1, 2),
        ],
        [
            (0, 4),
            (0, 4),
            (0, 4),
            (0, 4),
            (1, 4),
            (1, 2),
            (2, 2),
            (1, 4),
            (1, 2),
            (0, 4),
            (1, 2),
            (1, 2),
        ],
        [
            (1, 2),
            (1, 2),
            (1, 2),
            (0, 4),
            (1, 2),
            (1, 2),
            (1, 2),
            (1, 2),
            (1, 2),
            (0, 4),
            (1, 2),
            (1, 2),
        ],
    ];
    for (mode, kind, enabled) in [
        (0, TerminalEngineKind::Alacritty, false),
        #[cfg(feature = "terminal-ghostty")]
        (1, TerminalEngineKind::Ghostty, false),
        #[cfg(feature = "terminal-ghostty")]
        (2, TerminalEngineKind::Ghostty, true),
        #[cfg(feature = "terminal-native")]
        (0, TerminalEngineKind::Native, false),
        #[cfg(feature = "terminal-native")]
        (2, TerminalEngineKind::Native, true),
    ] {
        for (case, &wrap_cursor) in wrap_cursors[mode].iter().enumerate() {
            for cols in [40, 5] {
                check_case(kind, enabled, case, cols, wrap_cursor);
            }
        }
    }
}

#[test]
fn grapheme_default_survives_resets_and_child_can_toggle_it() {
    for &kind in CLUSTER_ENGINES {
        check_resets(kind);
    }
}

fn check_resets(kind: TerminalEngineKind) {
    let mut screen = TerminalScreen::with_engine(kind, 4, 40, 0);
    screen.process_bytes(b"\x1b[?2027$p");
    assert_eq!(screen.drain_responses(), [b"\x1b[?2027;2$y".to_vec()]);
    let mut screen = screen.with_grapheme_clustering(true);
    screen.process_bytes(b"\x1b[?2027l\x1b[?2027$p");
    assert_eq!(screen.drain_responses(), [b"\x1b[?2027;2$y".to_vec()]);
    // RIS and following text in one write must use the configured default.
    screen.process_bytes("\x1bc👨\u{200d}👩\u{200d}👧".as_bytes());
    assert_eq!(screen.render_snapshot().cursor_col, 2);
    screen.reset();
    screen.process_bytes("1\u{fe0f}\u{20e3}".as_bytes());
    assert_eq!(cells(&mut screen), [(0, 0, "1\u{fe0f}\u{20e3}".into(), 2)]);
    screen.process_bytes(b"\x1b[?2027l\x1bc\x1b[?2027$p");
    assert_eq!(screen.drain_responses(), [b"\x1b[?2027;1$y".to_vec()]);
    screen.process_bytes(b"\x1b[?2027l");
    screen.process_bytes("🇯🇵".as_bytes());
    assert_eq!(cells(&mut screen).len(), 2);
    screen.process_bytes(b"\r\n\x1b[?2027h");
    screen.process_bytes("🇵🇱🇫🇷".as_bytes());
    assert_eq!(
        &cells(&mut screen)[2..],
        &[(1, 0, "🇵🇱".into(), 2), (1, 2, "🇫🇷".into(), 2)]
    );
    let mut disabled = screen.with_grapheme_clustering(false);
    disabled.process_bytes(b"\x1b[?2027h\x1bc\x1b[?2027$p");
    assert_eq!(disabled.drain_responses(), [b"\x1b[?2027;2$y".to_vec()]);
}

#[test]
fn unicode_width_tui_placement() {
    for &kind in CLUSTER_ENGINES {
        check_placement(kind);
    }
}

fn check_placement(kind: TerminalEngineKind) {
    use unicode_width::UnicodeWidthStr;
    for enabled in [false, true] {
        for &(name, text) in CASES {
            let width = text.width();
            let mut screen =
                TerminalScreen::with_engine(kind, 4, 40, 0).with_grapheme_clustering(enabled);
            // A TUI writes a label then positions its next column using unicode-width.
            screen.process_bytes(text.as_bytes());
            let printed = screen.render_snapshot().cursor_col;
            screen.process_bytes(format!("\x1b[{}GX", width + 1).as_bytes());
            let frame = screen.capture_frame();
            println!(
                "TUI {enabled} {name} unicode-width={width} printed={printed} cells={:?}",
                cells(&mut screen)
            );
            assert_eq!(frame.cell(width as u16, 0).symbol, "X");
            if enabled {
                // unicode-width 0.2 treats a lone RI as one column; mode 2027 uses two
                // even with clustering on. Positioning X at column one erases that RI.
                assert_eq!(
                    usize::from(printed),
                    width + usize::from(name == "lone-ri"),
                    "{name}"
                );
            }
        }
    }
}

fn expected_cells(
    kind: TerminalEngineKind,
    enabled: bool,
    case: usize,
) -> Vec<(&'static str, usize)> {
    let text = CASES[case].1;
    let legacy: &[&[(&str, usize)]] = &[
        &[("1\u{fe0f}\u{20e3}", 1)],
        &[("#\u{fe0f}\u{20e3}", 1)],
        &[("❤\u{fe0f}", 1)],
        &[("❤\u{fe0e}", 1)],
        &[("🇯", 2), ("🇵", 2)],
        &[("🇯", 2)],
        &[("👨\u{200d}", 2), ("👩\u{200d}", 2), ("👧", 2)],
        &[("👍", 2), ("🏽", 2)],
        &[("☝", 1), ("🏻", 2)],
        &[("e\u{301}", 1)],
        &[("각", 2)],
        &[("字", 2)],
    ];
    match (kind, enabled, case) {
        (_, true, 3 | 9) => vec![(text, 1)],
        (_, true, _) => vec![(text, 2)],
        #[cfg(feature = "terminal-ghostty")]
        (TerminalEngineKind::Ghostty, _, _) => legacy[case].to_vec(),
        (_, _, 4) => vec![("🇯", 1), ("🇵", 1)],
        (_, _, 5) => vec![(text, 1)],
        _ => legacy[case].to_vec(),
    }
}

fn check_case(
    kind: TerminalEngineKind,
    enabled: bool,
    case: usize,
    cols: u16,
    wrap_cursor: (u16, u16),
) {
    let (name, text) = CASES[case];
    let input = format!("{}{text}", if cols == 5 { "abcd" } else { "" });
    let mut screen =
        TerminalScreen::with_engine(kind, 5, cols, 0).with_grapheme_clustering(enabled);
    screen.process_bytes(input.as_bytes());
    let expected = expected_cells(kind, enabled, case);
    let snapshot = screen.render_snapshot();
    println!(
        "{kind:?}/{enabled} {name} cols={cols} cursor={},{} cells={:?}",
        snapshot.cursor_row,
        snapshot.cursor_col,
        cells(&mut screen)
    );

    if cols == 40 {
        let actual = cells(&mut screen);
        assert_eq!(
            actual
                .iter()
                .map(|(_, _, text, width)| (text.as_str(), *width))
                .collect::<Vec<_>>(),
            expected,
            "{kind:?}/{enabled} {name}"
        );
        assert_eq!(
            snapshot.cursor_col as usize,
            expected.iter().map(|(_, width)| width).sum::<usize>()
        );
    } else {
        assert_eq!(
            (snapshot.cursor_row, snapshot.cursor_col),
            wrap_cursor,
            "{kind:?}/{enabled} {name}"
        );
    }
    // Feed every byte boundary, including inside UTF-8 and VS/ZWJ sequences: the result must be
    // the whole write's.
    let mut split = TerminalScreen::with_engine(kind, 5, cols, 0).with_grapheme_clustering(enabled);
    for byte in input.as_bytes() {
        split.process_bytes(std::slice::from_ref(byte));
    }
    assert_eq!(
        cells(&mut split),
        cells(&mut screen),
        "{kind:?}/{enabled} {name} cols={cols}"
    );
    let split_snapshot = split.render_snapshot();
    assert_eq!(
        (split_snapshot.cursor_row, split_snapshot.cursor_col),
        (snapshot.cursor_row, snapshot.cursor_col)
    );
    // Reading the render snapshot and captured frame must preserve cluster text.
    let frame = screen.capture_frame();
    for (_, _, text, _) in cells(&mut screen) {
        assert!(frame.cells.iter().any(|cell| cell.symbol == text));
    }
}

#[test]
fn selectors_after_snapshot_move_and_shrink_right_edge_glyphs() {
    for &kind in CLUSTER_ENGINES {
        let mut screen = TerminalScreen::with_engine(kind, 4, 5, 0).with_grapheme_clustering(true);
        screen.process_bytes("abcd❤".as_bytes());
        assert_eq!(screen.render_snapshot().cursor_row, 0);
        screen.take_damage();
        screen.process_bytes("\u{fe0f}".as_bytes());
        let snapshot = screen.render_snapshot();
        assert_eq!(
            (snapshot.cursor_row, snapshot.cursor_col),
            (1, 2),
            "{kind:?}"
        );
        assert!(snapshot.text.contains("❤\u{fe0f}"), "{kind:?}");
        match screen.take_damage() {
            TerminalDamage::Rows(rows) => {
                assert!(rows.iter().any(|r| r.row == 0 && r.right == 4));
                assert!(
                    rows.iter()
                        .any(|r| r.row == 1 && r.left == 0 && r.right >= 1)
                );
            }
            TerminalDamage::Full => {}
            TerminalDamage::None => panic!("missing damage for {kind:?}"),
        }
        screen.process_bytes("x⚡".as_bytes());
        assert!(screen.render_snapshot().text.contains('⚡'));
        screen.process_bytes("\u{fe0e}X".as_bytes());
        let frame = screen.capture_frame();
        assert_eq!(frame.cell(3, 1).symbol, "⚡\u{fe0e}", "{kind:?}");
        assert_eq!(frame.cell(4, 1).symbol, "X", "{kind:?}");
    }
}

#[cfg(feature = "terminal-native")]
#[test]
fn replay_restores_child_grapheme_mode_before_painting() {
    for (default, mode, column, reply) in [
        (false, b"\x1b[?2027h", 2, b"\x1b[?2027;1$y"),
        (true, b"\x1b[?2027l", 4, b"\x1b[?2027;2$y"),
    ] {
        let new = || {
            TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 8, 0)
                .with_grapheme_clustering(default)
        };
        let mut source = new();
        assert!(source.process_bytes(mode).modes_changed);
        source.process_bytes("👩‍💻X".as_bytes());
        assert_eq!(source.capture_frame().cell(column, 0).symbol, "X");

        let mut restored = new();
        restored.process_bytes(&source.export_replay_bytes());
        assert_eq!(cells(&mut restored), cells(&mut source));
        restored.process_bytes(b"\x1b[?2027$p");
        assert_eq!(restored.drain_responses(), [reply.to_vec()]);
    }
}

#[cfg(feature = "terminal-native")]
#[test]
fn clusters_stay_intact_through_history_and_replay() {
    let new = || {
        TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 8, 8)
            .with_grapheme_clustering(true)
    };
    let mut screen = new();
    screen.process_bytes("👨‍👩‍👧🇯🇵❤\u{fe0f}e\u{301}\r\nabc\r\ndef".as_bytes());
    let saved = cells(&mut screen);
    assert_eq!(
        &saved[..4],
        &[
            (0, 0, "👨‍👩‍👧".into(), 2),
            (0, 2, "🇯🇵".into(), 2),
            (0, 4, "❤\u{fe0f}".into(), 2),
            (0, 6, "e\u{301}".into(), 1),
        ]
    );
    let mut restored = new();
    restored.process_bytes(&screen.export_replay_bytes());
    assert_eq!(cells(&mut restored), saved);
    screen.resize(2, 1);
    screen.reset();
    screen.process_bytes("❤\u{fe0f}".as_bytes());
    assert_eq!(screen.capture_frame().cell(0, 0).symbol, "�");
}
