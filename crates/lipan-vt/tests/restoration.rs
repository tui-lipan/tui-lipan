use lipan_vt::integration::{
    DecodedHistorySnapshot, EngineConfig, EngineCursorShape, EngineCursorStyle, NativeEngine,
    TerminalEngine,
};
use lipan_vt::{CellAttrs, CellColor, Terminal};

#[test]
fn restored_vt_history_retains_styles_links_and_wide_cells_across_binary_roundtrip() {
    // TLVH version 1, eight columns, two history rows. A host may prepend them one at a time.
    let bytes = b"TLVH\x01\0\x08\0\x02\0\0\0\x1b[1;38;5;42mold\x1b[m\r\n\x1b]8;;https://example.org\x1b\\\xe7\x95\x8c\x1b]8;;\x1b\\\r\n";
    let config = EngineConfig {
        rows: 2,
        cols: 8,
        scrollback: 8,
        default_cursor_style: EngineCursorStyle {
            shape: EngineCursorShape::Block,
            blinking: false,
        },
    };
    let mut payload = bytes.to_vec();
    for pass in 0..2 {
        let mut decoded = DecodedHistorySnapshot::decode(&payload).unwrap();
        let mut engine = NativeEngine::new(config);
        for remaining in [1, 0] {
            engine
                .prepend_history_snapshot_step(&mut decoded, Some(1))
                .unwrap();
            assert_eq!(decoded.remaining_rows(), remaining);
        }
        assert_eq!(engine.history_size(), 2);
        let first = engine.row(0);
        let cell = &first.cells()[0];
        assert_eq!(cell.character(), 'o');
        assert!(cell.attributes().contains(CellAttrs::BOLD));
        assert_eq!(cell.foreground(), CellColor::Indexed(42));
        let next = engine.row(1);
        assert_eq!(next.cells()[0].character(), '界');
        assert_eq!(next.cells()[0].link(), Some("https://example.org"));
        assert!(
            next.cells()[1]
                .attributes()
                .contains(CellAttrs::WIDE_CHAR_SPACER)
        );
        if pass == 0 {
            payload.clear();
            assert!(engine.write_history_snapshot(&mut payload).unwrap());
        }
    }
}

#[test]
fn oversized_osc_discards_the_entire_command_and_recovers_after_split_st() {
    let mut term = Terminal::new(1, 8, 0);
    term.feed(b"\x1b]2;prior\x07\x1b]2;");
    for _ in 0..1024 {
        term.feed(&[b'x'; 4096]);
    }
    term.feed(b"tail\x1b");
    term.feed(b"\\ok");
    assert_eq!(term.title().as_deref(), Some("prior"));
    assert_eq!(term.text(), "ok");
    assert_eq!(term.bell_count(), 0);
}

#[test]
fn encoded_c1_after_a_long_run_preserves_order_and_query_position() {
    // Re-entering the run scanner after each byte of this prefix was quadratic.
    let mut term = Terminal::new(1, 128, 0);
    let mut bytes = vec![b'x'; 65536];
    bytes.extend_from_slice("\u{85}\r終\x1b[6n".as_bytes());
    let mut replies = Vec::new();
    term.feed_with(&bytes, |reply| replies.extend_from_slice(reply));
    assert_eq!(replies, b"\x1b[1;3R");
    assert_eq!(term.text(), format!("終{}", "x".repeat(126)));
}
