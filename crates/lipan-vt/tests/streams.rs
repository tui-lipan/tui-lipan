use lipan_vt::{CellAttrs, CellColor, Terminal, TerminalClipboardTarget, TerminalDamage};

#[test]
fn fragments_retain_graphemes_links_styles_and_replies() {
    let bytes = "\x1b[?2027h\x1b]8;;https://example.org\x1b\\\x1b[1;38;5;42m界e\u{301}\x1b[6n\x1b]8;;\x1b\\\x1b[m!";
    for chunk in [1, 2, 7, bytes.len()] {
        let mut term = Terminal::new(2, 12, 16);
        let mut replies = Vec::new();
        for part in bytes.as_bytes().chunks(chunk) {
            term.feed_with(part, |reply| replies.extend_from_slice(reply));
        }
        assert_eq!(replies, b"\x1b[1;4R");
        assert_eq!(term.text(), "界e\u{301}!\n");
        let row = term.row(0).unwrap();
        let cells = row.cells();
        assert_eq!(cells[0].foreground(), CellColor::Indexed(42));
        assert!(cells[0].attributes().contains(CellAttrs::BOLD));
        assert!(cells[1].attributes().contains(CellAttrs::WIDE_CHAR_SPACER));
        assert_eq!(cells[2].combining(), &['\u{301}']);
        assert_eq!(cells[2].link(), Some("https://example.org"));
        assert_eq!(cells[3].link(), None);
        assert!(term.row(term.total_lines()).is_none());
    }
}

#[test]
fn successive_truecolor_changes_preserve_prior_cells_and_other_attributes() {
    let mut input = String::from("\x1b[4m");
    for i in 0..32 {
        input += &format!("\x1b[38;2;{i};12;255m\x1b[48;2;0;{i};32m\x1b[58;2;99;100;{i}mx");
    }
    // Compound settings must still apply the final attribute. An invalid
    // component leaves the previous color intact.
    input += "\x1b[38;2;001;2;3;1m\x1b[48;2;0;256;0my";
    for chunk in [1, 13, 16, input.len()] {
        let mut term = Terminal::new(1, 40, 0);
        for part in input.as_bytes().chunks(chunk) {
            term.feed(part);
        }
        let row = term.row(0).unwrap();
        let cells = row.cells();
        for (i, cell) in (0u8..32).zip(cells) {
            assert_eq!(cell.foreground(), CellColor::Rgb(i, 12, 255));
            assert_eq!(cell.background(), CellColor::Rgb(0, i, 32));
            assert_eq!(cell.underline(), Some(CellColor::Rgb(99, 100, i)));
            assert_eq!(cell.attributes(), CellAttrs::UNDERLINE);
        }
        assert_eq!(cells[32].foreground(), CellColor::Rgb(1, 2, 3));
        assert_eq!(cells[32].background(), CellColor::Rgb(0, 31, 32));
        assert!(cells[32].attributes().contains(CellAttrs::BOLD));
    }
}

#[test]
fn synchronized_output_and_alternate_screen_survive_host_timeout() {
    let mut term = Terminal::new(2, 8, 2);
    term.feed(b"one\r\ntwo\r\nthree");
    assert_eq!(term.history_size(), 1);
    term.feed(b"\x1b[?1049h\x1b[H\x1b[?2026hhello\x1b[6n\x1b[?2026$p");
    assert!(term.is_alternate_screen());
    assert!(term.sync_pending());
    let mut replies = Vec::new();
    term.flush_sync(|reply| replies.extend_from_slice(reply));
    assert_eq!(replies, b"\x1b[1;6R\x1b[?2026;1$y");
    assert!(!term.sync_pending());
    assert_eq!(term.text(), "hello\n");
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.text(), "one\ntwo\nthree");
    term.resize(3, 10);
    let mut size = Vec::new();
    term.feed_with(b"\x1b[18t", |b| size.extend_from_slice(b));
    assert_eq!(size, b"\x1b[8;3;10t");
    term.take_damage();
    term.reset();
    assert_eq!(term.take_damage(), TerminalDamage::Full);
    assert_eq!(term.text(), "\n\n");
}

#[test]
fn reentering_the_alternate_screen_resets_saved_cursor_and_keyboard_stack() {
    // Leave text, a saved cursor and two keyboard modes on the alternate screen.
    let bytes = b"\x1b[?1049h\x1b[>1u\x1b[>3u\x1b[2;3H\x1b7\x1b(0q\x1b(B\x1b[?1049l\
                  \x1b[?1049h\x1b[?u\x1b[<u\x1b[?u\x1b8\x1b[6n";
    for chunk in [1, 17, bytes.len()] {
        let mut term = Terminal::new(2, 8, 2);
        let mut replies = Vec::new();
        for part in bytes.chunks(chunk) {
            term.feed_with(part, |reply| replies.extend_from_slice(reply));
        }
        assert_eq!(replies, b"\x1b[?0u\x1b[?0u\x1b[1;1R");
        assert_eq!(term.text(), "\n");
    }
}

#[test]
fn clipboard_is_a_request_to_the_host() {
    let mut term = Terminal::new(0, 0, 0);
    term.feed(b"\x1b]52;c;aGVsbG8=\x07");
    let requests = term.drain_clipboard_events();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].target, TerminalClipboardTarget::Clipboard);
    assert_eq!(requests[0].text, "hello");
    assert!(term.drain_clipboard_events().is_empty());
}

#[test]
fn short_reads_preserve_wrap_and_resume_split_controls() {
    let mut term = Terminal::new(2, 16, 1);
    term.feed(b"0123456789abcdef\r\n0123456789abcdef");
    term.feed(b"\r\nabcdefghijklmnop");
    assert_eq!(term.history_size(), 1);
    assert!(!term.row(1).unwrap().wrapped());
    term.feed(b"\x1b[");
    term.feed(b"31m\rABCDEFGHIJKLM");
    term.feed(b"NOP\r\n0123456789abcdef\x1b[6");
    let mut response = Vec::new();
    term.feed_with(b"n", |b| response.extend_from_slice(b));
    assert_eq!(response, b"\x1b[2;16R");
    assert_eq!(
        term.text(),
        "0123456789abcdef\nABCDEFGHIJKLMNOP\n0123456789abcdef"
    );
    assert_eq!(
        term.row(1).unwrap().cells()[15].foreground(),
        CellColor::Named(lipan_vt::NamedColor::Red)
    );
}

#[test]
fn split_colors_survive_an_edit_and_unicode_reflow() {
    for read_first in [false, true] {
        let mut term = Terminal::new(1, 12, 4);
        term.feed(b"old\r\n\x1b[38;5;");
        term.feed(b"42mAB\x1b[48;2;1;");
        if read_first {
            assert_eq!(
                term.row(1).unwrap().cells()[0].foreground(),
                CellColor::Indexed(42)
            );
        }
        // A private marker or an intermediate before the final "m"
        // prevents a split control from changing the current colors.
        term.feed(b"2;3m\x1b[>4;2");
        term.feed(b"m\x1b[31 ");
        term.feed(b"mCD\x1b[0");
        term.feed(b"m\x1b[3Gx\x1b[5G");
        term.feed("界".as_bytes());
        term.resize(1, 4);
        term.resize(1, 12);
        assert_eq!(term.text(), "old\nABxD界");
        let row = term.row(1).unwrap();
        let cells = row.cells();
        assert_eq!(cells[1].foreground(), CellColor::Indexed(42));
        assert_eq!(cells[2].foreground(), CellColor::FOREGROUND);
        assert_eq!(cells[3].foreground(), CellColor::Indexed(42));
        assert_eq!(cells[3].background(), CellColor::Rgb(1, 2, 3));
        assert!(cells[5].attributes().contains(CellAttrs::WIDE_CHAR_SPACER));
    }
}

#[test]
fn synchronized_output_ends_at_the_first_reset_containing_mode_2026() {
    for end in [
        b"\x1b[?2026;25l".as_slice(),
        b"\x1b[?25;02026l",
        b"\x1b[?25;2026;7l",
    ] {
        let input = [
            b"\x1b[?2026hA\x1b[?2026$p".as_slice(),
            end,
            b"B\x1b[6n\x1b[?2026$p",
        ]
        .concat();
        for chunk in 1..=input.len() {
            let mut term = Terminal::new(4, 4, 0);
            let mut replies = Vec::new();
            for part in input.chunks(chunk) {
                term.feed_with(part, |r| replies.extend_from_slice(r));
            }
            assert!(!term.sync_pending(), "end={end:?}, chunk={chunk}");
            assert_eq!(term.text(), "AB\n\n\n");
            assert!(!term.cursor().visible);
            assert_eq!(replies, b"\x1b[?2026;1$y\x1b[1;3R\x1b[?2026;2$y");
        }
    }
}

#[test]
fn long_synchronized_frames_stop_at_the_first_real_boundary() {
    // Split the introducer, parameters and final byte before a long read.
    // The following frame must remain pending at every cut.
    for (end, expected) in [("\x1b[?2026l", "A"), ("\x1b[?25;2026l", "A"), ("\x1bc", "")] {
        let start = format!("\x1b[?2026h{}\rA{end}", "\x1b[0m".repeat(80));
        let input = format!("{start}B\x1b[?2026h{}", "cl".repeat(128));
        for cut in 0..=start.len() {
            let mut term = Terminal::new(1, 8, 2);
            term.feed(&input.as_bytes()[..cut]);
            term.feed(&input.as_bytes()[cut..]);
            assert!(term.sync_pending());
            assert_eq!(term.text(), format!("{expected}B"), "end={end:?} cut={cut}");
        }
    }
}

#[test]
fn reset_discards_the_held_screen_and_releases_later_input() {
    let input = b"\x1b[?2026hArchived\x1bcB\x1b[6n";
    for cut in 0..=input.len() {
        let mut term = Terminal::new(1, 10, 0);
        let mut replies = Vec::new();
        for part in [&input[..cut], &input[cut..]] {
            term.feed_with(part, |r| replies.extend_from_slice(r));
        }
        assert!(!term.sync_pending(), "cut {cut}");
        assert_eq!(term.text(), "B");
        assert_eq!(replies, b"\x1b[1;2R");
    }
}

#[test]
fn unrelated_and_cancelled_resets_leave_synchronized_output_pending() {
    let mut term = Terminal::new(1, 8, 0);
    term.feed(b"\x1b[?2026hA\x1b[?12026;25l\x1b[2026l\x1b[?2026;25\x18l");
    assert!(term.sync_pending());
    assert_eq!(term.text(), "");
    let mut replies = Vec::new();
    term.feed_with(b"\x1b[?2026$p\x1b[?2026l", |r| replies.extend_from_slice(r));
    assert_eq!(replies, b"\x1b[?2026;1$y");
    assert_eq!(term.text(), "Al");
}

#[test]
fn cursor_color_changes_damage_the_visible_cursor_cell() {
    let mut term = Terminal::new(2, 6, 0);
    term.feed(b"abc");
    term.take_damage();
    for change in [b"\x1b]12;#12ab34\x07".as_slice(), b"\x1b]112\x07"] {
        term.feed(change);
        assert_eq!(
            term.take_damage(),
            TerminalDamage::Rows(vec![lipan_vt::DamagedRow {
                row: 0,
                left: 3,
                right: 3
            }])
        );
        term.feed(change);
        assert_eq!(term.take_damage(), TerminalDamage::None);
    }
}

#[test]
fn split_synchronized_update_releases_replies_before_the_next_short_run() {
    let mut term = Terminal::new(1, 12, 0);
    let mut replies = Vec::new();
    term.feed(b"ab\x1b[?202");
    term.feed(b"6h");
    term.feed_with(b"cd\x1b[6n\x1b[?20", |r| replies.extend_from_slice(r));
    assert!(replies.is_empty());
    assert_eq!(term.text(), "ab");
    term.feed_with(b"26lef\x1b[6", |r| replies.extend_from_slice(r));
    assert_eq!(replies, b"\x1b[1;5R");
    assert_eq!(term.text(), "abcdef");
    term.feed_with(b"n", |r| replies.extend_from_slice(r));
    assert_eq!(replies, b"\x1b[1;5R\x1b[1;7R");
}

#[test]
fn indexing_at_the_margin_moves_once_before_the_next_print() {
    // IND and RI keep the physical column, including when a scroll
    // occurs at the edge. A subsequent print must not wrap again.
    for (input, expected) in [
        ("ab\x1bDX", "ab\n X"),
        ("\r\nab\x1bMX", " X\nab"),
        ("\r\nab\x1bDX", "ab\n X"),
        ("ab\x1bMX", " X\nab"),
    ] {
        for chunk in 1..=input.len() {
            let mut term = Terminal::new(2, 2, 0);
            for part in input.as_bytes().chunks(chunk) {
                term.feed(part);
            }
            assert_eq!(term.text(), expected, "{input:?} chunk={chunk}");
        }
    }
}

#[test]
fn reentering_the_alternate_screen_cancels_its_pending_wrap() {
    for enter in ["\x1b[?47h", "\x1b[?1049h"] {
        let mut term = Terminal::new(2, 2, 0);
        term.feed(enter.as_bytes());
        term.feed(b"ab\x1b[?1049hX");
        assert_eq!(term.text(), " X\n", "{enter:?}");
    }
    let mut term = Terminal::new(2, 2, 0);
    term.feed(b"ab\x1b[?1049hX");
    assert_eq!(term.text(), "  \nX");
    term.feed(b"\x1b[?1049lZ");
    assert_eq!(term.text(), "ab\nZ");
}

#[test]
fn short_reads_preserve_line_feed_columns_and_carriage_returns() {
    // CR cancels a pending wrap. LF alone keeps the current column
    // unless newline mode is set. Consecutive CRLFs must scroll a blank.
    for motion in [b'\n', 0x0b, 0x0c] {
        let input = [b'a', b'b', motion, b'X'];
        for chunk in 1..=input.len() {
            for rows in [1, 2] {
                let mut term = Terminal::new(rows, 2, 8);
                for part in input.chunks(chunk) {
                    term.feed(part);
                }
                assert_eq!(term.text(), "ab\n X", "motion={motion} chunk={chunk}");
                assert!(!term.row(0).unwrap().wrapped());
            }
        }
    }

    let bytes = b"12345678\rAB\nCD\r\nEF\r\n\r\nGH";
    for chunk in 1..=bytes.len() {
        for (newline, second) in [(false, "  CD"), (true, "CD")] {
            let mut term = Terminal::new(3, 8, 2);
            if newline {
                term.feed(b"\x1b[20h\x1b[2J\x1b[1;1H\x1b[m");
            }
            for part in bytes.chunks(chunk) {
                term.feed(part);
            }
            assert_eq!(
                term.text(),
                format!("AB345678\n{second}\nEF\n\nGH"),
                "chunk={chunk}"
            );
            assert_eq!(term.cursor().column, 2);
            assert!(!term.row(0).unwrap().wrapped());
        }
    }
}

#[test]
fn repeated_text_crosses_wraps_and_scrolls_like_literal_input() {
    // Change style after printing the base. REP must use the current pen.
    for prefix in [b"\x1b[34m".as_slice(), b"\x1b[4h", b"\x1b[?7l", b"\x1b(0"] {
        let mut rep = Terminal::new(4, 13, 8);
        let mut plain = Terminal::new(4, 13, 8);
        for term in [&mut rep, &mut plain] {
            term.feed("界abcdef\r\nxxq".as_bytes());
            term.feed(prefix);
            term.take_damage();
        }
        rep.feed(b"\x1b[26");
        rep.feed(b"3b");
        plain.feed(&[b'q'; 263]);
        for update in [
            b"".as_slice(),
            b"\x1b[H\x1bM!\x1b[2T",
            b"\x1b[2;4r\x1b[2;1H\x1bM",
        ] {
            rep.feed(update);
            plain.feed(update);
            assert_eq!(rep.text(), plain.text());
            assert_eq!(rep.cursor(), plain.cursor());
            assert_eq!(rep.take_damage(), plain.take_damage());
            for i in 0..rep.total_lines() {
                let (a, b) = (rep.row(i).unwrap(), plain.row(i).unwrap());
                assert_eq!(a.wrapped(), b.wrapped());
                assert_eq!(a.cells(), b.cells());
            }
        }
    }
}

#[test]
fn split_clusters_keep_their_width_and_current_style() {
    let mut t = Terminal::new(2, 24, 1);
    t.feed(b"\x1b[?2027h");
    for color in [3, 5] {
        t.feed(format!("\r\x1b[38;5;{color}m").as_bytes());
        for byte in "🇵🇱🧑🏽‍🚀❤️z".as_bytes() {
            t.feed(&[*byte]);
        }
        let row = t.row(0).unwrap();
        let cells = row.cells();
        assert_eq!(t.cursor().column, 7);
        assert_eq!(cells[0].combining(), &['🇱']);
        assert_eq!(cells[2].combining(), &['🏽', '\u{200d}', '🚀']);
        assert_eq!(cells[4].combining(), &['\u{fe0f}']);
        for x in [0, 2, 4] {
            assert_eq!(cells[x].foreground(), CellColor::Indexed(color));
            assert!(
                cells[x + 1]
                    .attributes()
                    .contains(CellAttrs::WIDE_CHAR_SPACER)
            );
        }
    }
    t.feed(b"\xf0\x9f");
    t.feed(b"\x1b[32m!");
    assert_eq!(t.text(), "🇵🇱🧑🏽‍🚀❤️z�!\n");
    assert_eq!(
        t.row(0).unwrap().cells()[8].foreground(),
        CellColor::Named(lipan_vt::NamedColor::Green)
    );
}

#[test]
fn inserted_runs_keep_the_suffix_and_clear_split_wide_glyphs() {
    for chunk in [1, 3, 64] {
        let mut term = Terminal::new(1, 12, 4);
        term.feed(b"abcdefghijkl");
        assert_eq!(term.row(0).unwrap().cells()[5].character(), 'f');
        for part in b"\r\x1b[3C\x1b[4h0123".chunks(chunk) {
            term.feed(part);
        }
        assert_eq!(term.text(), "abc0123defgh");
        term.feed(b"\x1b[4l\r\n");
        term.feed("a界bcdefg界h".as_bytes());
        // Both the insertion point and the cutoff bisect a wide glyph.
        for part in b"\r\x1b[2C\x1b[4h\x1b[38;5;42mXY".chunks(chunk) {
            term.feed(part);
        }
        assert_eq!(term.text(), "abc0123defgh\na XY bcdefg");
        let cells = term.row(1).unwrap();
        assert_eq!(cells.cells()[3].foreground(), CellColor::Indexed(42));
        assert_eq!(cells.cells()[4].foreground(), CellColor::FOREGROUND);
        assert!(cells.cells().iter().all(|c| {
            !c.attributes()
                .intersects(CellAttrs::WIDE_CHAR | CellAttrs::WIDE_CHAR_SPACER)
        }));
    }
}

#[test]
fn shorter_redraw_clips_styles_before_the_row_scrolls() {
    for chunk in [1, 4, 64] {
        let mut term = Terminal::new(1, 24, 4);
        term.feed(b"\x1b[38;5;42mwaiting for input");
        assert_eq!(term.row(0).unwrap().cells()[10].character(), 'r');
        for part in b"\rdone\x1b[m\x1b[K".chunks(chunk) {
            term.feed(part);
        }
        assert_eq!(term.text(), "done");
        term.feed(b"\r\nnext");
        let row = term.row(0).unwrap();
        assert_eq!(row.cells()[3].foreground(), CellColor::Indexed(42));
        assert_eq!(row.cells()[4].foreground(), CellColor::FOREGROUND);
        assert_eq!(term.text(), "done\nnext");
    }
}

#[test]
fn inserting_and_deleting_columns_moves_styles_across_a_read_and_scroll() {
    for chunk in [1, 3, 64] {
        let mut term = Terminal::new(1, 16, 4);
        term.feed(b"ab\x1b[38;5;42mCDEF\x1b[mghij");
        assert_eq!(
            term.row(0).unwrap().cells()[2].foreground(),
            CellColor::Indexed(42)
        );
        for part in b"\r\x1b[2C\x1b[3@XYZ".chunks(chunk) {
            term.feed(part);
        }
        assert_eq!(term.text(), "abXYZCDEFghij");
        let row = term.row(0).unwrap();
        assert_eq!(row.cells()[4].foreground(), CellColor::FOREGROUND);
        assert_eq!(row.cells()[5].foreground(), CellColor::Indexed(42));
        for part in b"\r\x1b[4C\x1b[3P\r\nnext".chunks(chunk) {
            term.feed(part);
        }
        assert_eq!(term.text(), "abXYEFghij\nnext");
        let row = term.row(0).unwrap();
        assert_eq!(row.cells()[4].foreground(), CellColor::Indexed(42));
        assert_eq!(row.cells()[5].foreground(), CellColor::Indexed(42));
        assert_eq!(row.cells()[6].foreground(), CellColor::FOREGROUND);
    }
}

#[test]
fn backspaces_cancel_wrap_and_stop_at_the_margin_across_read_boundaries() {
    let mut input = vec![8; 9];
    input.extend_from_slice(b"\x1b[6nX");
    input.extend_from_slice(&[8; 24]);
    input.extend_from_slice(b"\x1b[6nY");
    for cut in 0..=input.len() {
        let mut term = Terminal::new(1, 16, 0);
        term.feed(b"0123456789abcdef");
        let mut replies = Vec::new();
        for part in [&input[..cut], &input[cut..]] {
            term.feed_with(part, |reply| replies.extend_from_slice(reply));
        }
        assert_eq!(replies, b"\x1b[1;7R\x1b[1;1R");
        assert_eq!(term.text(), "Y12345X789abcdef");
    }
}

#[test]
fn erase_after_unicode_keeps_the_linked_prompt_through_edits_and_scroll() {
    for chunk in [1, 7, 256] {
        let mut term = Terminal::new(1, 40, 4);
        term.feed("前の入力".as_bytes());
        let prompt = b"\r\x1b]8;;https://example.org\x1b\\\x1b[1;32mgo> \x1b[m\x1b]8;;\x1b\\\x1b[K";
        for part in prompt.chunks(chunk) {
            term.feed(part);
        }
        assert_eq!(term.text(), "go> ");
        assert_eq!(
            term.row(0).unwrap().cells()[3].link(),
            Some("https://example.org")
        );
        term.feed(b"file\x1b[4D\x1b[3@new\r\nnext");
        assert_eq!(term.text(), "go> newfile\nnext");
        let row = term.row(0).unwrap();
        assert_eq!(row.cells()[3].link(), Some("https://example.org"));
        assert!(row.cells()[3].attributes().contains(CellAttrs::BOLD));
        assert_eq!(row.cells()[4].link(), None);
        assert_eq!(row.cells()[4].foreground(), CellColor::FOREGROUND);
    }
}

#[test]
fn large_shifts_move_wide_and_colored_cells_and_drop_the_clipped_pair() {
    for n in [16, 17, 21, 32] {
        let mut term = Terminal::new(1, 100, 0);
        term.feed("🦀> \x1b[31m界tail\x1b[m".as_bytes());
        // The new right edge falls between the two cells of the last glyph.
        term.feed(format!("\x1b[{}G界\x1b[5G\x1b[{n}@", 100 - n).as_bytes());
        assert_eq!(term.text(), format!("🦀> {}界tail", " ".repeat(n)));
        let row = term.row(0).unwrap();
        assert_eq!(
            row.cells()[4 + n].foreground(),
            CellColor::Named(lipan_vt::NamedColor::Red)
        );
        assert!(
            row.cells()[5 + n]
                .attributes()
                .contains(CellAttrs::WIDE_CHAR_SPACER)
        );
        assert_eq!(row.cells()[99].attributes(), CellAttrs::empty());
        term.feed(format!("\x1b[{n}P").as_bytes());
        assert_eq!(term.text(), "🦀> 界tail");
        assert_eq!(
            term.row(0).unwrap().cells()[4].foreground(),
            CellColor::Named(lipan_vt::NamedColor::Red)
        );
    }
}

#[test]
fn clipboard_limits_keep_an_ordered_prefix_until_drained() {
    let mut term = Terminal::new(1, 8, 0);
    // Empty writes consume event slots too. RIS preserves pending host requests.
    term.feed(b"\x1b]52;c;YQ==\x07");
    term.feed(&b"\x1b]52;c;\x07".repeat(1023));
    term.feed(b"\x1bc\x1b]52;c;Yg==\x07");
    let requests = term.drain_clipboard_events();
    assert_eq!(requests.len(), 1024);
    assert_eq!(requests[0].text, "a");
    assert!(requests[1..].iter().all(|r| r.text.is_empty()));

    // Each payload decodes to 1.5 MiB. The third would exceed 4 MiB.
    // Once a write is dropped, smaller requests cannot overtake it.
    for _ in 0..3 {
        term.feed(b"\x1b]52;p;");
        for _ in 0..512 {
            term.feed(&[b'A'; 4096]);
        }
        term.feed(b"\x07");
    }
    term.feed(b"\x1bc\x1b]52;c;Yg==\x07");
    let requests = term.drain_clipboard_events();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| r.target == TerminalClipboardTarget::Selection && r.text.len() == 1536 * 1024)
    );

    term.feed(b"\x1b]52;c;Yw==\x07");
    assert_eq!(term.drain_clipboard_events()[0].text, "c");
}
