use super::super::super::super::{MouseEncoding, MouseMode, TerminalCellSize, TerminalScreen};
use super::super::super::TerminalEngineKind;
use crate::style::{CaretShape, TerminalCursorStyle};
use crate::widgets::terminal::ModifyOtherKeys;

fn native_screen(rows: u16, cols: u16) -> TerminalScreen {
    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20)
}

fn replies(screen: &mut TerminalScreen, input: &[u8]) -> Vec<Vec<u8>> {
    screen.process_bytes(input);
    screen.drain_responses()
}

fn replies_concat(screen: &mut TerminalScreen, input: &[u8]) -> String {
    String::from_utf8(replies(screen, input).concat()).expect("ASCII VT reply")
}

#[test]
fn decrqss_reports_sgr_cursor_style_margins_and_denies_unknown_without_echo() {
    let mut screen = native_screen(10, 40);
    // Default pen, default cursor style (blinking block = 1), full margins (1..10).
    assert_eq!(
        replies(&mut screen, b"\x1bP$qm\x1b\\\x1bP$q q\x1b\\\x1bP$qr\x1b\\"),
        vec![
            b"\x1bP1$r0m\x1b\\".to_vec(),
            b"\x1bP1$r1 q\x1b\\".to_vec(),
            b"\x1bP1$r1;10r\x1b\\".to_vec(),
        ]
    );

    // Rich SGR including undercurl, named/indexed/RGB colors and underline color.
    assert_eq!(
        replies(
            &mut screen,
            b"\x1b[1;2;3;4:3;7;8;9;31;48;5;200;58;2;10;20;30m\x1bP$qm\x1b\\",
        ),
        vec![b"\x1bP1$r0;1;2;3;4:3;7;8;9;31;48:5:200;58:2::10:20:30m\x1b\\".to_vec()]
    );

    // Bright named fg/bg and RGB fg.
    assert_eq!(
        replies(&mut screen, b"\x1b[0;92;104m\x1bP$qm\x1b\\"),
        vec![b"\x1bP1$r0;92;104m\x1b\\".to_vec()]
    );
    assert_eq!(
        replies(
            &mut screen,
            b"\x1b[0;4:5;38;2;1;2;3;48;2;4;5;6m\x1bP$qm\x1b\\"
        ),
        vec![b"\x1bP1$r0;4:5;38:2::1:2:3;48:2::4:5:6m\x1b\\".to_vec()]
    );

    // DECSCUSR and DECSTBM queries reflect updates.
    assert_eq!(
        replies(
            &mut screen,
            b"\x1b[4 q\x1b[3;8r\x1bP$q q\x1b\\\x1bP$qr\x1b\\"
        ),
        vec![
            b"\x1bP1$r4 q\x1b\\".to_vec(),
            b"\x1bP1$r3;8r\x1b\\".to_vec(),
        ]
    );

    // Unsupported/invalid bounded selectors answer invalid (0$r) and never echo payload bytes.
    assert_eq!(
        replies(
            &mut screen,
            b"\x1bP$qs\x1b\\\x1bP$q\" q\x1b\\\x1bP$qSECRET\x1b\\\x1bP$q\x1b\\",
        ),
        vec![
            b"\x1bP0$r\x1b\\".to_vec(),
            b"\x1bP0$r\x1b\\".to_vec(),
            b"\x1bP0$r\x1b\\".to_vec(),
            b"\x1bP0$r\x1b\\".to_vec(),
        ]
    );

    // Non-zero DCS params and overlong (>16 byte) payloads are ignored silently.
    let mut overlong = b"\x1bP$q".to_vec();
    overlong.extend(std::iter::repeat_n(b'm', 64));
    overlong.extend_from_slice(b"\x1b\\");
    assert!(replies(&mut screen, b"\x1bP1$qm\x1b\\").is_empty());
    assert!(replies(&mut screen, &overlong).is_empty());
}

#[test]
fn dcs_queries_are_split_invariant_and_drop_aborted_sequences() {
    // Aborted DCS via CAN (0x18), SUB (0x1a), or intervening ESC/CSI must never reply,
    // even if a standalone ST follows later.
    let mut screen = native_screen(6, 20);
    let aborted = b"\x1bP$qm\x18\x1b\\\x1bP$qm\x1a\x1b\\\x1bP$qm\x1b[A\x1b\\\x1bP$qm\x1b7\x1b\\\x1bP+q4D73\x18\x1b\\";
    assert!(replies(&mut screen, aborted).is_empty());
    for byte in aborted {
        assert!(replies(&mut screen, std::slice::from_ref(byte)).is_empty());
    }

    // vte emits no intermediate dispatch for these aborted strings.
    for bytes in [
        &b"\x1bP$qm\x1b\x1b\\"[..],
        b"\x1bP$qm\x1b_foo\x1b\\",
        b"\x1bP$qm\x1b[1\x1b\\",
        b"\x1bP$qm\x9c\x1b\\",
        b"\x1b[?2026h\x1bP$qm\x1b^ignored\x1b\\\x1b[?2026l",
    ] {
        for cut in 0..=bytes.len() {
            let mut s = native_screen(6, 20);
            s.process_bytes(&bytes[..cut]);
            s.process_bytes(&bytes[cut..]);
            assert!(s.drain_responses().is_empty(), "{bytes:?} split at {cut}");
        }
    }

    // Valid DECRQSS and XTGETTCAP must produce identical replies for every single-byte cut.
    let stream = b"\x1b[0;4:3m\x1bP$qm\x1b\\\x1bP$q q\x1b\\\x1bP+q524742;4d73\x1b\\";
    let mut whole_screen = native_screen(6, 20);
    let whole = replies(&mut whole_screen, stream);
    assert_eq!(whole.len(), 4);

    for cut in 1..stream.len() {
        let mut split_screen = native_screen(6, 20);
        let mut got = replies(&mut split_screen, &stream[..cut]);
        got.extend(replies(&mut split_screen, &stream[cut..]));
        assert_eq!(got, whole, "diverged at cut {cut}");
    }

    // Splitting specifically between ESC and '\' holds the reply until '\' arrives.
    let mut split_st = native_screen(6, 20);
    assert!(replies(&mut split_st, b"\x1bP$qm\x1b").is_empty());
    assert_eq!(
        replies(&mut split_st, b"\\"),
        vec![b"\x1bP1$r0m\x1b\\".to_vec()]
    );
}

#[test]
fn xtgettcap_answers_static_allowlist_and_denies_unknown_or_malformed() {
    let mut screen = native_screen(6, 20);
    // Mixed case hex, multiple keys, unknown keys mixed in.
    let got = replies(
        &mut screen,
        b"\x1bP+q524742;5463;5375;636f6c6f7273;436f;536d756c78;4d73;544E;DEADBEEF\x1b\\",
    );
    assert_eq!(
        got,
        vec![
            b"\x1bP1+r524742=38\x1b\\".to_vec(),
            b"\x1bP1+r5463\x1b\\".to_vec(),
            b"\x1bP1+r5375\x1b\\".to_vec(),
            b"\x1bP1+r636F6C6F7273=323536\x1b\\".to_vec(),
            b"\x1bP1+r436F=323536\x1b\\".to_vec(),
            b"\x1bP1+r536D756C78=5C455B343A25703125646D\x1b\\".to_vec(),
            b"\x1bP1+r4D73=5C455D35323B25703125733B25703225735C303037\x1b\\".to_vec(),
        ]
    );

    // Non-hex byte or overlong payload (>256 B) is silently ignored.
    assert!(replies(&mut screen, b"\x1bP+q5463;not-hex\x1b\\").is_empty());
    let mut big = b"\x1bP+q".to_vec();
    for _ in 0..60 {
        big.extend_from_slice(b"5463;");
    }
    big.extend_from_slice(b"\x1b\\");
    assert!(replies(&mut screen, &big).is_empty());

    // Key count within the byte cap is still bounded to 16 entries.
    let mut many = b"\x1bP+q".to_vec();
    for i in 0..24 {
        if i != 0 {
            many.push(b';');
        }
        many.extend_from_slice(b"5463");
    }
    many.extend_from_slice(b"\x1b\\");
    assert_eq!(replies(&mut screen, &many).len(), 16);
}

#[cfg(feature = "terminal-ghostty")]
#[test]
fn decrqss_and_xtgettcap_match_ghostty_on_shared_queries() {
    let probe = b"\x1b[0;1;4:3;38;2;12;34;56;48;5;200m\x1bP$qm\x1b\\\
                  \x1b[4 q\x1bP$q q\x1b\\\
                  \x1b[2;7r\x1bP$qr\x1b\\\
                  \x1bP$qz\x1b\\\
                  \x1bP+q524742;5463;5375;4158;5854;66756C6C6B6264;616D;626365;78656E6C;636F6C6F7273;436F;536D756C78;536574756C63;73657472676266;73657472676262;544E\x1b\\\
                  \x1bP+q5373;5365;4D73;53796E63;4533;4245;4244;5053;5045;6665;6664;6B78494E;6B784F5554;584D;786D\x1b\\\
                  \x1bP+q7369746D;7269746D;736D7878;726D7878;736D637570;726D637570;7536;7537;7538;7539;5256;5852\x1b\\";
    let mut native = TerminalScreen::with_engine(TerminalEngineKind::Native, 10, 40, 10);
    let mut ghostty = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, 10, 40, 10);
    let native_probe = replies(&mut native, probe);
    assert_eq!(native_probe.len(), 4 + 42);
    assert_eq!(native_probe, replies(&mut ghostty, probe));

    // Differential check against Ghostty on alt-screen 47h -> 1049h/1049l, DECSTR,
    // XTSAVE/XTRESTORE, DECRQM (including ANSI permanently-reset modes and ?1048),
    // DECXCPR, DA3, DECID, CTC, DECST8C, OSC 12 query, DECALN, and XTWINOPS 16/19 t.
    let cell = TerminalCellSize {
        width: 9,
        height: 18,
    };
    native.set_cell_size(cell);
    ghostty.set_cell_size(cell);
    let controls = b"\x1b[?47ha\x1b[?1049h\x1b[?1049l\
                     \x1b[2;4H\x1b7\x1b[4;6H\x1b[?47h\x1b[?1049l\x1b[6n\
                     \x1b[?1;66;1004;2004h\x1b[?1;66;1004;2004s\x1b[?1;66;1004;2004l\
                     \x1b[?1;66;1004;2004r\x1b[?66$p\x1b[?1007$p\x1b[?117$p\
                     \x1b[?1048$p\x1b[?1048h\x1b[?1048$p\x1b[?1048l\x1b[?1048$p\
                     \x1b[1$p\x1b[5$p\x1b[7$p\x1b[10$p\x1b[11$p\x1b[13$p\x1b[19$p\x1b[9$p\
                     \x1b[3;7r\x1b[?6h\x1b[2;4H\x1b[6n\x1b[?6n\
                     \x1b[!p\x1b[?6$p\x1bP$qr\x1b\\\
                     \x1b[5W\x1b[1;5H\x1b[0W\x1b[1;1H\t\x1b[6n\x1b[2W\x1b[1;1H\t\x1b[6n\x1b[?5W\
                     \x1b]12;#112233\x07\x1b]12;?\x07\x1b]112\x07\
                     \x1b[2;5r\x1b[?6h\x1b#8\x1b[6n\x1b[?6$p\x1bP$qr\x1b\\\
                     \x1bZ\x1b[=c\x1b[16t\x1b[19t";
    assert_eq!(
        replies(&mut native, controls),
        replies(&mut ghostty, controls)
    );
    assert_eq!(
        native.render_snapshot().text,
        ghostty.render_snapshot().text
    );
    assert_eq!(native.key_modes(), ghostty.key_modes());
}

#[test]
fn decstr_soft_reset_restores_modes_pen_margins_and_cursor_style_without_clearing_screen() {
    let mut screen = native_screen(6, 20);
    screen.set_default_cursor_style(TerminalCursorStyle {
        shape: CaretShape::Bar,
        blinking: false,
    });
    // Populate screen, move cursor, set modes, margins, pen, charset, saved cursor, style, title, mouse.
    screen.process_bytes(
        b"keep-me\x1b[3;5H\x1b7\x1b[2;5r\x1b[?6h\x1b[?25l\x1b[?7l\x1b[?1h\x1b=\x1b[4h\
          \x1b[1;31m\x1b(0\x1b[2 q\x1b]2;stay\x07\x1b[?1002;1006;2004h\x1b[2;4H",
    );
    // Parameterized DECSTR (`CSI 1 ! p`) is ignored.
    screen.process_bytes(b"\x1b[1!p");
    assert!(!screen.render_snapshot().cursor_visible);

    // Valid DECSTR (`CSI ! p`).
    screen.process_bytes(b"\x1b[!p");
    let snap = screen.render_snapshot();
    // Screen contents and cursor position remain untouched.
    assert!(snap.text.starts_with("keep-me"), "{:?}", snap.text);
    assert_eq!((snap.cursor_row, snap.cursor_col), (2, 3));
    assert!(snap.cursor_visible);
    // Cursor style resets back to host default (steady bar).
    assert_eq!(
        (snap.cursor_shape, snap.cursor_blinking),
        (CaretShape::Bar, false)
    );
    // Title and mouse/paste modes remain untouched.
    assert_eq!(screen.title().as_deref(), Some("stay"));
    assert_eq!(screen.mouse_mode().mode, MouseMode::ButtonEvent);
    assert_eq!(screen.mouse_mode().encoding, MouseEncoding::Sgr);
    assert!(screen.key_modes().bracketed_paste);
    // Cursor/keypad modes reset.
    assert!(!screen.key_modes().app_cursor);
    assert!(!screen.key_modes().app_keypad);

    // Modes (IRM=4, origin=?6, wrap=?7, cursor=?25), margins (1..6), SGR (0m) all reset.
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[4$p\x1b[?6$p\x1b[?7$p\x1b[?25$p\x1b[?66$p\x1bP$qm\x1b\\\x1bP$qr\x1b\\",
        ),
        "\x1b[4;2$y\x1b[?6;2$y\x1b[?7;1$y\x1b[?25;1$y\x1b[?66;2$y\x1bP1$r0m\x1b\\\x1bP1$r1;6r\x1b\\"
    );

    // Saved cursor was reset to home (0, 0), and charset reset to ASCII.
    screen.process_bytes(b"\x1b8q");
    let after = screen.render_snapshot();
    assert_eq!((after.cursor_row, after.cursor_col), (0, 1));
    assert!(after.text.starts_with("qeep-me"), "{:?}", after.text);
}

#[test]
fn xtsave_and_xtrestore_preserve_private_modes_with_safe_defaults() {
    let mut screen = native_screen(6, 20);
    // Restoring unsaved modes keeps safe defaults (cursor visible, autowrap on, alt-scroll on).
    screen.process_bytes(b"\x1b[?25;7;1007r");
    assert_eq!(
        replies_concat(&mut screen, b"\x1b[?25$p\x1b[?7$p\x1b[?1007$p"),
        "\x1b[?25;1$y\x1b[?7;1$y\x1b[?1007;1$y"
    );

    // Save custom mode set, flip every mode, then restore.
    screen.process_bytes(
        b"\x1b[?1;66;1004;1006;2004h\x1b[?25;1007l\x1b[?12l\
          \x1b[?1;12;25;66;1004;1006;1007;2004s\
          \x1b[?1;66;1004;1006;2004l\x1b[?25;1007;12h\
          \x1b[?1;12;25;66;1004;1006;1007;2004r",
    );
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[?1$p\x1b[?12$p\x1b[?25$p\x1b[?66$p\x1b[?1004$p\x1b[?1006$p\x1b[?1007$p\x1b[?2004$p",
        ),
        "\x1b[?1;1$y\x1b[?12;2$y\x1b[?25;2$y\x1b[?66;1$y\x1b[?1004;1$y\x1b[?1006;1$y\x1b[?1007;2$y\x1b[?2004;1$y"
    );

    // XTRESTORE on alt-screen mode 1049 must not spuriously switch screens.
    screen.process_bytes(b"\x1b[?1049h\x1b[?1049r");
    assert!(screen.is_alternate_screen());
    screen.process_bytes(b"\x1b[?1049l");

    // RIS clears saved modes back to defaults.
    screen.process_bytes(b"\x1bc\x1b[?1;66;2004r");
    assert!(!screen.key_modes().app_cursor);
    assert!(!screen.key_modes().app_keypad);
    assert!(!screen.key_modes().bracketed_paste);
}

#[test]
fn mode_queries_device_queries_and_vim_tmux_sequences_match_references() {
    let mut screen = native_screen(10, 30);
    screen.set_cell_size(TerminalCellSize {
        width: 9,
        height: 18,
    });

    // Mode 66 (DECNKM) unified with ESC = / ESC >.
    screen.process_bytes(b"\x1b=");
    assert!(screen.key_modes().app_keypad);
    assert_eq!(replies_concat(&mut screen, b"\x1b[?66$p"), "\x1b[?66;1$y");
    screen.process_bytes(b"\x1b[?66l");
    assert!(!screen.key_modes().app_keypad);
    assert_eq!(replies_concat(&mut screen, b"\x1b[?66$p"), "\x1b[?66;2$y");

    // Mode 1007 (alternate scroll) defaults to set, toggles, and updates mode_fingerprint.
    assert_eq!(
        replies_concat(&mut screen, b"\x1b[?1007$p"),
        "\x1b[?1007;1$y"
    );
    let mutation = screen.process_bytes(b"\x1b[?1007l");
    assert!(mutation.modes_changed);
    assert_eq!(
        replies_concat(&mut screen, b"\x1b[?1007$p"),
        "\x1b[?1007;2$y"
    );

    // DECECM (?117) is permanently reset (4); unsupported modes (?2048, ?69, ?2031) stay 0.
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[?117$p\x1b[?2048$p\x1b[?69$p\x1b[?2031$p"
        ),
        "\x1b[?117;4$y\x1b[?2048;0$y\x1b[?69;0$y\x1b[?2031;0$y"
    );
    // Malformed multi-parameter DECRQM is ignored.
    assert!(replies(&mut screen, b"\x1b[?25;7$p").is_empty());

    // DECID (ESC Z), DA1, DA2, DA3, and rejecting multi-param DA.
    assert_eq!(
        replies(&mut screen, b"\x1bZ\x1b[c\x1b[>c\x1b[=c\x1b[0;1c"),
        vec![
            b"\x1b[?62;22c".to_vec(),
            b"\x1b[?62;22c".to_vec(),
            b"\x1b[>0;1;0c".to_vec(),
            b"\x1bP!|00000000\x1b\\".to_vec(),
        ]
    );

    // XTQMODKEYS (CSI ? 4 m) tracks XTMODKEYS changes.
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[?4m\x1b[>4;1m\x1b[?4m\x1b[>4;2m\x1b[?4m\x1b[>4n\x1b[?4m",
        ),
        "\x1b[>4;0m\x1b[>4;1m\x1b[>4;2m\x1b[>4;0m"
    );

    // CPR (CSI 6 n) and DECXCPR (CSI ? 6 n) honor origin mode.
    assert_eq!(
        replies_concat(&mut screen, b"\x1b[4;7H\x1b[6n\x1b[?6n"),
        "\x1b[4;7R\x1b[?4;7;1R"
    );
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[3;8r\x1b[?6h\x1b[2;5H\x1b[6n\x1b[?6n\x1b[?6l\x1b[r"
        ),
        "\x1b[2;5R\x1b[?2;5;1R"
    );

    // XTWINOPS 14/16/18/19 answer geometry; 21 (window title readback) is strictly denied.
    screen.process_bytes(b"\x1b]2;sensitive\x07");
    assert_eq!(
        replies(
            &mut screen,
            b"\x1b[14t\x1b[16t\x1b[18t\x1b[19t\x1b[21t\x1b[14;2t"
        ),
        vec![
            b"\x1b[4;180;270t".to_vec(),
            b"\x1b[6;18;9t".to_vec(),
            b"\x1b[8;10;30t".to_vec(),
            b"\x1b[9;10;30t".to_vec(),
        ]
    );
    // Icon-only title push/pop (22;1t / 23;1t) leaves window title stack untouched.
    screen.process_bytes(b"\x1b[22;2t\x1b]2;inner\x07\x1b[22;1t\x1b]2;changed\x07\x1b[23;1t");
    assert_eq!(screen.title().as_deref(), Some("changed"));
    screen.process_bytes(b"\x1b[23;2t");
    assert_eq!(screen.title().as_deref(), Some("sensitive"));
}

#[test]
fn decstbm_alt_screen_tabs_selective_erase_and_ls2_ls3_edge_cases() {
    let mut screen = native_screen(6, 24);

    // DECSTBM rejects degenerate 1-row region (`top == bottom`) and >2 params.
    screen.process_bytes(b"\x1b[2;5r\x1b[3;3r\x1b[1;4;5r");
    assert_eq!(
        replies_concat(&mut screen, b"\x1bP$qr\x1b\\"),
        "\x1bP1$r2;5r\x1b\\"
    );
    screen.process_bytes(b"\x1b[r");

    // Modes 47 and 1047 do not clobber primary screen's DECSC saved cursor; 1049 does.
    screen.process_bytes(b"\x1b[2;4H\x1b7\x1b[4;6H\x1b[?47h\x1b[?47l\x1b8");
    let snap = screen.render_snapshot();
    assert_eq!((snap.cursor_row, snap.cursor_col), (1, 3));
    screen.process_bytes(b"\x1b[4;6H\x1b[?1047h\x1b[?1047l\x1b8");
    let snap = screen.render_snapshot();
    assert_eq!((snap.cursor_row, snap.cursor_col), (1, 3));
    screen.process_bytes(b"\x1b[4;6H\x1b[?1049h\x1b[?1049l\x1b8");
    let snap = screen.render_snapshot();
    assert_eq!((snap.cursor_row, snap.cursor_col), (3, 5));

    // DECSET 1049 clears the alternate screen even when already on it (after 47h or 1049h).
    screen.process_bytes(b"\x1b[?47ha\x1b[?1049h");
    assert!(screen.is_alternate_screen());
    assert_eq!(screen.text_lines(0, 1)[0], "");
    screen.process_bytes(b"b\x1b[?1049h");
    assert!(screen.is_alternate_screen());
    assert_eq!(screen.text_lines(0, 1)[0], "");
    screen.process_bytes(b"\x1b[?1049l");
    assert!(!screen.is_alternate_screen());

    // Mode 47 preserves alternate screen contents across leave/re-enter; 1047 clears on exit.
    screen.process_bytes(b"\x1b[?47h\x1b[1;1Hkept\x1b[?47l\x1b[?47h");
    assert_eq!(screen.text_lines(0, 1)[0], "kept");
    screen.process_bytes(b"\x1b[?1047l\x1b[?47h");
    assert_eq!(screen.text_lines(0, 1)[0], "");
    screen.process_bytes(b"\x1b[?47l");

    // DECST8C (CSI ? 5 W) restores 8-column tab stops after TBC 3 cleared them.
    screen.process_bytes(b"\x1b[1;1H\x1b[3g\t");
    assert_eq!(screen.render_snapshot().cursor_col, 23);
    screen.process_bytes(b"\x1b[1;1H\x1b[?5W\t");
    assert_eq!(screen.render_snapshot().cursor_col, 8);

    // DECSEL (CSI ? K) and DECSED (CSI ? J) erase line/display.
    screen.process_bytes(b"\x1b[1;1Habcdef\x1b[1;4H\x1b[?0K");
    let live_top = screen.total_scrollback_rows();
    assert_eq!(screen.text_lines(live_top, live_top + 1)[0], "abc");
    screen.process_bytes(b"\x1b[?2J");
    assert_eq!(screen.render_snapshot().text.trim(), "");

    // LS2 (ESC n) and LS3 (ESC o) select G2 / G3 charsets.
    screen.process_bytes(b"\x1b[1;1H\x1b*0\x1b+B\x1bnq\x1boq\x0f");
    let live_top = screen.total_scrollback_rows();
    assert_eq!(screen.text_lines(live_top, live_top + 1)[0], "─q");
}

#[test]
fn vertical_position_relative_obeys_origin_mode_across_scroll_margins() {
    for &kind in super::super::super::ENGINES {
        for (setup, expected_row) in [("\n", 3), ("\x1b[?6h", 2)] {
            let mut screen = TerminalScreen::with_engine(kind, 4, 7, 10);
            screen.process_bytes(format!("\x1b[2;3r{setup}ab\x1b[2e").as_bytes());
            let frame = screen.render_snapshot();
            assert_eq!(
                (frame.cursor_row, frame.cursor_col),
                (expected_row, 2),
                "{kind:?}"
            );
        }
    }
}

#[test]
fn decstr_and_xtmodkeys_disable_reset_modify_other_keys() {
    let mut screen = native_screen(6, 20);
    screen.process_bytes(b"\x1b[>4;2m\x1b[?1002;2004h");
    assert_eq!(
        screen.key_modes().modify_other_keys,
        ModifyOtherKeys::Level2
    );
    assert_eq!(replies_concat(&mut screen, b"\x1b[?4m"), "\x1b[>4;2m");

    // Parameterized DECSTR is ignored and must not clear modifyOtherKeys.
    screen.process_bytes(b"\x1b[1!p");
    assert_eq!(
        screen.key_modes().modify_other_keys,
        ModifyOtherKeys::Level2
    );

    // Valid DECSTR resets modifyOtherKeys while keeping mouse and bracketed paste.
    let mutation = screen.process_bytes(b"\x1b[!p");
    assert!(mutation.modes_changed);
    assert_eq!(screen.key_modes().modify_other_keys, ModifyOtherKeys::Off);
    assert!(screen.key_modes().bracketed_paste);
    assert_eq!(screen.mouse_mode().mode, MouseMode::ButtonEvent);
    assert_eq!(replies_concat(&mut screen, b"\x1b[?4m"), "\x1b[>4;0m");

    // `CSI > n` with omitted resource disables modifyOtherKeys too.
    screen.process_bytes(b"\x1b[>4;1m");
    assert_eq!(
        screen.key_modes().modify_other_keys,
        ModifyOtherKeys::Level1
    );
    let mutation = screen.process_bytes(b"\x1b[>n");
    assert!(mutation.modes_changed);
    assert_eq!(screen.key_modes().modify_other_keys, ModifyOtherKeys::Off);
    assert_eq!(replies_concat(&mut screen, b"\x1b[?4m"), "\x1b[>4;0m");
}

#[test]
fn decrst_1049_restores_primary_saved_cursor_across_engines() {
    // Entering via ?47h does not save primary's cursor, so leaving via ?1049l must restore
    // primary's DECSC saved cursor (defaulting to home 0,0). Matches Alacritty and Ghostty.
    for &kind in super::super::super::ENGINES {
        let mut screen = TerminalScreen::with_engine(kind, 4, 10, 10);
        screen.process_bytes(b"\r\n\x1b[?47h\x1b8\x1b[?1049l");
        let snap = screen.render_snapshot();
        assert_eq!((snap.cursor_row, snap.cursor_col), (0, 0), "{kind:?}");
    }

    // Explicit primary DECSC survives ?47h and is restored by ?1049l.
    let mut screen = native_screen(6, 20);
    screen.process_bytes(b"\x1b[2;4H\x1b7\x1b[4;6H\x1b[?47h\x1b[5;8H\x1b[?1049l");
    let snap = screen.render_snapshot();
    assert_eq!((snap.cursor_row, snap.cursor_col), (1, 3));

    // Redundant ?1049l while already on primary remains a no-op.
    screen.process_bytes(b"\x1b[3;5H\x1b[?1049l");
    let snap = screen.render_snapshot();
    assert_eq!((snap.cursor_row, snap.cursor_col), (2, 4));
}

#[test]
fn decset_1049_clears_alt_screen_with_active_background_across_engines() {
    use crate::style::Color;
    // Fuzz seed 81278 (4x6): entering alt screen with a non-default background fills alt blanks
    // using the active background color (BCE) across repeated 1049h/1049l cycles.
    let mut frames = Vec::new();
    for &kind in super::super::super::ENGINES {
        let mut screen = TerminalScreen::with_engine(kind, 4, 6, 10);
        screen.process_bytes(b"\x1b[44m\x1b[?1049h\x1b[?1049l\x1b[?1049h");
        let frame = screen.capture_frame();
        let bgs: Vec<Vec<Color>> = (0..4)
            .map(|r| frame.row(r).iter().map(|c| c.bg).collect())
            .collect();
        assert_eq!(bgs[0][0], Color::Blue, "{kind:?}");
        frames.push((kind, bgs));
    }
    let reference = &frames[0].1;
    for (kind, bgs) in &frames[1..] {
        assert_eq!(bgs, reference, "{kind:?}");
    }
}

#[test]
#[cfg(feature = "terminal")]
fn decrst_1049_preserves_reflowed_primary_cursor_after_hidden_resize() {
    // Resizing while on the alternate screen reflows the hidden primary screen and moves its
    // cursor. Leaving via ?1049l must preserve that reflowed primary cursor so subsequent text
    // continues after "fgh" instead of restoring stale pre-reflow DECSC coordinates (0, 8 -> 0, 4)
    // and overwriting "abcde".
    let run = |kind, rows, cols| {
        let mut screen = TerminalScreen::with_engine(kind, 4, 10, 20);
        screen.process_bytes(b"abcdefgh\x1b[?1049halt");
        screen.resize(rows, cols);
        screen.process_bytes(b"\x1b[?1049lX");
        let snap = screen.render_snapshot();
        (
            snap.cursor_row,
            snap.cursor_col,
            screen.text_lines(0, screen.total_text_lines()),
        )
    };
    let reference = run(TerminalEngineKind::Alacritty, 4, 5);
    assert!(
        reference.2.iter().any(|line| line == "abcde")
            && reference.2.iter().any(|line| line == "fghX"),
        "unexpected Alacritty reflow: {reference:?}"
    );
    let native = run(TerminalEngineKind::Native, 4, 5);
    assert!(
        native.2.iter().any(|line| line == "abcde") && native.2.iter().any(|line| line == "fghX"),
        "Native failed to preserve reflowed cursor: {native:?}"
    );
    assert_eq!(native.1, reference.1, "{native:?} vs {reference:?}");

    // Narrowing then re-widening while hidden on alt screen matches Alacritty completely.
    let roundtrip = |kind| {
        let mut screen = TerminalScreen::with_engine(kind, 4, 10, 20);
        screen.process_bytes(b"line0\r\nline1\r\nabcdefgh\x1b[?1049halt");
        screen.resize(4, 5);
        screen.resize(4, 10);
        screen.process_bytes(b"\x1b[?1049lX");
        let snap = screen.render_snapshot();
        (
            snap.cursor_row,
            snap.cursor_col,
            screen.text_lines(0, screen.total_text_lines()),
        )
    };
    assert_eq!(
        roundtrip(TerminalEngineKind::Native),
        roundtrip(TerminalEngineKind::Alacritty)
    );

    // Height shrink while hidden on alt screen also keeps the relocated primary cursor.
    let shrink = |kind| {
        let mut screen = TerminalScreen::with_engine(kind, 4, 10, 20);
        screen.process_bytes(b"r0\r\nr1\r\nr2\r\nabc\x1b[?1049halt");
        screen.resize(2, 10);
        screen.process_bytes(b"\x1b[?1049lX");
        let snap = screen.render_snapshot();
        (
            snap.cursor_row,
            snap.cursor_col,
            screen.text_lines(0, screen.total_text_lines()),
        )
    };
    assert_eq!(
        shrink(TerminalEngineKind::Native),
        shrink(TerminalEngineKind::Alacritty)
    );
}

#[test]
fn decrqm_reports_ansi_fixed_modes_srm_and_dec_1048() {
    let mut screen = native_screen(6, 20);
    // ECMA-48 unimplemented ANSI modes report permanently reset (4); SRM (12) is permanently set (3).
    for mode in [1, 5, 7, 10, 11, 13, 14, 15, 16, 17, 18, 19] {
        assert_eq!(
            replies_concat(&mut screen, format!("\x1b[{mode}$p").as_bytes()),
            format!("\x1b[{mode};4$y")
        );
    }
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[12$p\x1b[12l\x1b[12$p\x1b[9$p\x1b[32772$p"
        ),
        "\x1b[12;3$y\x1b[12;3$y\x1b[9;0$y\x1b[32772;0$y"
    );

    // DEC private mode 1048 (save/restore cursor) reports 2 -> 1 -> 2, and resets on RIS.
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b[?1048$p\x1b[?1048h\x1b[?1048$p\x1b[?1048l\x1b[?1048$p\x1b[?1048h\x1bc\x1b[?1048$p"
        ),
        "\x1b[?1048;2$y\x1b[?1048;1$y\x1b[?1048;2$y\x1b[?1048;2$y"
    );
}

#[test]
fn osc_12_query_tracks_active_cursor_color_and_titles_stay_bounded() {
    let mut screen = native_screen(6, 20);
    // Setting cursor color via OSC 12 is reflected in subsequent OSC 12;? queries and cleared by OSC 112.
    assert_eq!(
        replies_concat(
            &mut screen,
            b"\x1b]12;#112233\x07\x1b]12;?\x07\x1b]12;?\x1b\\\x1b]112\x07\x1b]12;?\x07"
        ),
        "\x1b]12;rgb:1111/2222/3333\x07\x1b]12;rgb:1111/2222/3333\x1b\\\x1b]12;rgb:ffff/ffff/ffff\x07"
    );

    // OSC 2 without a separator parameter leaves the current title untouched.
    screen.process_bytes(b"\x1b]2;kept\x07\x1b]2\x07");
    assert_eq!(screen.title().as_deref(), Some("kept"));

    // Overlong titles (including multibyte UTF-8 at the boundary) are capped safely.
    let mut huge = b"\x1b]2;".to_vec();
    huge.extend("é".repeat(1200).as_bytes());
    huge.push(0x07);
    screen.process_bytes(&huge);
    let title = screen.title().expect("bounded title");
    assert!(title.len() <= 1024, "title length {}", title.len());
    assert!(title.starts_with("ééé"));
}

#[test]
fn ctc_tabs_decaln_kitty_keyboard_and_xtwinops_enforce_parameters() {
    let mut screen = native_screen(6, 24);

    // CTC (`CSI W`): 5 clears all stops, 0/omitted sets stop at cursor, 2 clears stop at cursor.
    screen.process_bytes(b"\x1b[5W\x1b[1;5H\x1b[W\x1b[1;1H\t");
    assert_eq!(screen.render_snapshot().cursor_col, 4);
    screen.process_bytes(b"\x1b[2W\x1b[1;1H\t");
    assert_eq!(screen.render_snapshot().cursor_col, 23);
    // Multi-param CTC is ignored.
    screen.process_bytes(b"\x1b[1;5H\x1b[0;2W\x1b[1;1H\t");
    assert_eq!(screen.render_snapshot().cursor_col, 23);

    // DECALN (`ESC # 8`) resets margins and origin mode, homes cursor, and fills with 'E'.
    screen.process_bytes(b"\x1b[2;5r\x1b[?6h\x1b[2;3H\x1b#8");
    let snap = screen.render_snapshot();
    assert_eq!((snap.cursor_row, snap.cursor_col), (0, 0));
    assert!(snap.text.lines().all(|line| line == "E".repeat(24)));
    assert_eq!(
        replies_concat(&mut screen, b"\x1b[?6$p\x1bP$qr\x1b\\"),
        "\x1b[?6;2$y\x1bP1$r1;6r\x1b\\"
    );

    // Kitty keyboard validation: parameterized query and invalid `=` modes are ignored.
    assert!(replies(&mut screen, b"\x1b[?1u\x1b[?1;2u").is_empty());
    screen.process_bytes(b"\x1b[=5u\x1b[=1;0u\x1b[=1;4u\x1b[=1;1;2u\x1b[>1;2u\x1b[<1;2u");
    assert_eq!(replies_concat(&mut screen, b"\x1b[?u"), "\x1b[?5u");
    screen.process_bytes(b"\x1b[=2;2u\x1b[=1;3u");
    assert_eq!(replies_concat(&mut screen, b"\x1b[?u"), "\x1b[?6u");

    // XTWINOPS 22/23 reject >3 parameters while honoring valid 2-param title stack operations.
    screen.process_bytes(
        b"\x1b]2;base\x07\x1b[22;2t\x1b]2;next\x07\x1b[22;2;0;99t\x1b]2;top\x07\x1b[23;2;0;99t",
    );
    assert_eq!(screen.title().as_deref(), Some("top"));
    screen.process_bytes(b"\x1b[23;2t");
    assert_eq!(screen.title().as_deref(), Some("base"));
}

#[test]
fn inserting_or_deleting_lines_returns_to_line_home_inside_the_margins() {
    // ECMA-48 sections 8.3.32 (DL) and 8.3.67 (IL). A print after
    // an edit at the right margin must not consume a stale wrap.
    for command in ["\x1b[L", "\x1b[M"] {
        let mut screen = native_screen(4, 4);
        screen.process_bytes(b"head\r\n1234\r\nnext\r\nfoot\x1b[2;3r\x1b[2;1Habcd");
        assert_eq!(
            replies_concat(&mut screen, format!("{command}\x1b[6nX").as_bytes()),
            "\x1b[2;1R",
            "{command:?}"
        );
        let expected = if command == "\x1b[L" {
            ["head", "X", "abcd", "foot"]
        } else {
            ["head", "Xext", "", "foot"]
        };
        assert_eq!(screen.text_lines(0, 4), expected);
        screen.process_bytes(b"\x1b[1;3H");
        assert_eq!(
            replies_concat(&mut screen, format!("{command}\x1b[6n").as_bytes()),
            "\x1b[1;3R"
        );
        assert_eq!(screen.text_lines(0, 4), expected);
    }
}

#[test]
fn erasing_or_shifting_cells_cancels_a_pending_wrap() {
    // xterm resets the wrap flag in ICH, DCH, ECH, EL, ED and their
    // selective forms. The next print overwrites the right margin.
    for (command, expected) in [
        ("@", "aX"),
        ("P", "aX"),
        ("X", "aX"),
        ("K", "aX"),
        ("1K", " X"),
        ("2K", " X"),
        ("J", "aX"),
        ("2J", " X"),
        ("?K", "aX"),
        ("?2J", " X"),
    ] {
        let mut live = native_screen(3, 2);
        live.process_bytes(format!("ab\x1b[{command}").as_bytes());
        let mut restored = native_screen(3, 2);
        restored.process_bytes(&live.export_replay_bytes());
        for screen in [&mut live, &mut restored] {
            assert_eq!(
                replies_concat(screen, b"\x1b[6nX"),
                "\x1b[1;2R",
                "{command}"
            );
            // ED 2 may keep the old page in scrollback, so read the viewport.
            let text = screen.render_snapshot().text;
            assert_eq!(text.lines().next(), Some(expected), "{command}");
        }
    }
    // Scrollback-only and unknown modes leave the wrap pending.
    for command in ["3J", "5K"] {
        let mut screen = native_screen(3, 2);
        screen.process_bytes(format!("ab\x1b[{command}X").as_bytes());
        assert_eq!(screen.text_lines(0, 2), ["ab", "X"], "{command}");
    }
}

#[test]
fn selective_erase_preserves_protected_text_and_pen_through_replay() {
    for chunk in [1, 4096] {
        let mut live = native_screen(4, 12);
        // SGR resets colors, but not DECSCA. Leave the pen protected at
        // the checkpoint so the first new character must survive as well.
        let setup = "\x1b[1\"q\x1b[31mA\x1b[0m中\x1b[2\"qB\r\n\x1b[1\"qC";
        for part in setup.as_bytes().chunks(chunk) {
            live.process_bytes(part);
        }
        let mut restored = native_screen(4, 12);
        restored.process_bytes(&live.export_replay_bytes());
        for screen in [&mut live, &mut restored] {
            screen.process_bytes(b"D\x1b[0\"qE\x1b[?2J");
            assert_eq!(screen.total_scrollback_rows(), 0);
            assert_eq!(screen.text_lines(0, 2), ["A中", "CD"]);
            screen.process_bytes(b"\x1b[1;3H\x1b[?K");
            assert_eq!(screen.text_lines(0, 1)[0], "A中");
            screen.process_bytes(b"\x1b[2K");
            assert_eq!(screen.text_lines(0, 1)[0], "");
        }
    }
}

#[test]
fn selective_erase_honors_line_and_display_limits() {
    for (command, expected) in [
        ("?0K", ["abc", "A B", "def"]),
        ("?1K", ["abc", "A BC", "def"]),
        ("?2K", ["abc", "A B", "def"]),
        ("?0J", ["abc", "A B", ""]),
        ("?1J", ["", "A BC", "def"]),
        ("?2J", ["", "A B", ""]),
    ] {
        let mut s = native_screen(3, 10);
        s.process_bytes(b"abc\r\n\x1b[1\"qA\x1b[0\"qx\x1b[1\"qB\x1b[0\"qC\r\ndef");
        s.process_bytes(format!("\x1b[2;2H\x1b[{command}").as_bytes());
        assert_eq!(s.text_lines(0, 3), expected, "{command}");
    }
}
