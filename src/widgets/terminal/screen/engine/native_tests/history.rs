use crate::{TerminalEngineKind, TerminalScreen};

#[test]
fn clustered_history_preserves_boundaries_and_rep_after_bulk_input() {
    // Mix simple rows with rules that need the preceding glyph, including
    // a Hangul trailing jamo, a voicing mark and a regional indicator.
    let mut input = "\x1b[?2027h".to_owned();
    for tail in ["가\u{11a8}", "か\u{3099}", "А\u{483}", "🇺🇸", "👩🏿‍🦯", "終"] {
        for _ in 0..40 {
            input.push_str("Привет! Ω\r\nカタカナ。\r\n한글─│╯\r\n😀🦀\r\n");
        }
        input.push_str(tail);
        input.push_str("\r\n\x1b[2b\r\n");
    }
    // Repeat the first message after changing the prefix. Include
    // controls and a same-length non-ASCII prefix between matches.
    for _ in 0..16 {
        for prefix in ["00", "01", "00", "é", "12", "ZZ"] {
            input.push_str(&format!("{prefix}世界  \r\n"));
        }
    }
    input.push_str("\x07X世界  \r\n\x1b[2bX");
    let run = |read| {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 1000);
        for chunk in input.as_bytes().chunks(read) {
            s.process_bytes(chunk);
        }
        let replay = s.export_replay_bytes();
        s.resize(4, 5);
        (replay, s.export_replay_bytes(), s.capture_frame())
    };
    let expected = run(1);
    for size in [1031, usize::MAX] {
        assert_eq!(run(size), expected, "read {size}");
    }
}

#[test]
fn narrow_runs_keep_column_offsets_across_edits_and_reflow() {
    let run = |read: usize, erase: bool| {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 18, 18);
        s.process_bytes(b"\x1b[?2027h\r\n\r\n\r\n");
        for suffix in [
            "  ",
            "  ",
            "\x1b[2b",
            "\x1b[16Gx",
            "\x1b[4GX",
            "\x1b[32m x \x1b[m",
            "\u{483}",
            "1234567",
            "123456  X",
            "1234567X",
            "а",
            "б",
        ] {
            // Erasing a fresh blank row takes it through ordinary cell editing.
            if erase {
                s.process_bytes(b"\x1b[K");
            }
            let line = format!("éź привет Ω{suffix}\r\n");
            for part in line.as_bytes().chunks(read) {
                s.process_bytes(part);
            }
        }
        let replay = s.export_replay_bytes();
        s.resize(4, 9);
        (replay, s.export_replay_bytes(), s.capture_frame())
    };
    let expected = run(1, true);
    for size in [1, 16, 17, 18, 19, 20, 64] {
        assert_eq!(run(size, false), expected, "read {size}");
    }
}

#[test]
fn ascii_history_tracks_changes_across_word_and_row_boundaries() {
    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 35, 40);
    let mut rows = vec!["a".repeat(35); 32];
    for (row, changes) in rows.iter_mut().zip((0..=7).cycle()) {
        for i in [0, 7, 8, 15, 16, 34, 24].into_iter().take(changes) {
            row.replace_range(i..=i, "z");
        }
    }
    screen.process_bytes(rows.join("\r\n").as_bytes());
    assert_eq!(screen.text_lines(0, rows.len()), rows);
}

#[test]
fn repeated_log_lines_keep_their_edits_when_the_base_leaves_history() {
    let mut bytes = String::new();
    for (job, copies) in [(0, 7), (1, 25), (2, 1024), (3, 5)] {
        bytes.push_str(&format!("\x1b[32mworker {job} finished\x1b[m\r\n").repeat(copies));
    }
    let run = |read| {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 40, 23);
        s.process_bytes(b"old\r\nlines\r\nhere\r\n");
        s.set_scrollback(1);
        for part in bytes.as_bytes().chunks(read) {
            s.process_bytes(part);
        }
        let original = s.text_lines(0, 23);
        s.resize(3, 10);
        (
            s.export_replay_bytes(),
            s.scrollback_lineage(),
            s.scrollback_offset(),
            original,
        )
    };
    let single = run(1);
    assert!(single.3[0].starts_with("worker 2"));
    assert!(single.3[22].starts_with("worker 3"));
    for chunk in [512, 4096, bytes.len()] {
        assert_eq!(single, run(chunk), "read size {chunk}");
    }
}

#[test]
fn unicode_history_matches_fragmented_edits_through_restore_and_resize() {
    // Start with an occupied grid and a control prefix. Cross the batch
    // boundary and vary both the UTF-8 length and the width layout.
    let mut input = String::from("\x1b[H\x1b7\x1b[0m");
    for i in 0..540 {
        input.push_str(["plain", "文書一 ", "文書é  ", "文書ü", "🌊日", "漢⼀", "🖋"][i % 7]);
        input.push_str("\r\n");
    }
    let run = |tail: &str, size| {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 8, 39);
        s.process_bytes("start\r\n漢字".as_bytes());
        for chunk in format!("{input}{tail}").as_bytes().chunks(size) {
            s.process_bytes(chunk);
        }
        s.process_bytes(b"\x1b[2b\x1b[6n");
        let replay = s.export_replay_bytes();
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 8, 39);
        restored.process_bytes(&replay);
        assert_eq!(restored.export_replay_bytes(), replay);
        restored.resize(5, 3);
        restored.resize(4, 8);
        (
            replay,
            restored.export_replay_bytes(),
            s.scrollback_lineage().evicted_lines,
            s.drain_responses(),
        )
    };
    for tail in [
        "漢字\r\n",
        "漢字     \r\n",
        "e\u{301}漢\r\n",
        "漢\t字\r\n",
        "語\x1b[1m \r\n",
    ] {
        let expected = run(tail, 1);
        for size in [1031, usize::MAX] {
            assert_eq!(run(tail, size), expected, "tail {tail:?}, read {size}");
        }
    }
}
