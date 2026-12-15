use super::super::CellAttrs;
use unicode_width::UnicodeWidthStr;
// Fixed wire values exercise interoperability independently of the encoder.
const ROW_FULL_PLAIN: u8 = 0;
const ROW_FULL_STYLED: u8 = 1;
const ROW_PACKED: u8 = 2;
const ROW_PATCH_UNICODE: u8 = 5;
const ROW_WRAPPED_BIT: u8 = 0x80;
const VT_HISTORY_MAGIC: &[u8; 4] = b"TLVH";
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::widgets::terminal::{TerminalEngineKind, TerminalHistorySnapshot, TerminalScreen};

fn new_native(rows: u16, cols: u16, scrollback: usize) -> TerminalScreen {
    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, scrollback)
}

fn export_snapshot(screen: &TerminalScreen) -> Vec<u8> {
    let mut buf = Vec::new();
    assert!(screen.write_history_snapshot(&mut buf).unwrap());
    buf
}

fn make_tlnh(cols: u16, dict: &[(u8, char, u16)], rows: &[Vec<u8>]) -> Vec<u8> {
    let mut b = b"TLNH\x01\x00".to_vec();
    b.extend_from_slice(&cols.to_le_bytes());
    b.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes()); // styles
    b.push(dict.len() as u8);
    for &(slot, c, flags) in dict {
        b.push(slot);
        b.extend_from_slice(&(c as u32).to_le_bytes());
        b.extend_from_slice(&flags.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    b.extend_from_slice(&0u32.to_le_bytes()); // bases
    for row in rows {
        b.extend_from_slice(row);
    }
    b
}

#[test]
fn round_trip_preserves_ascii_cjk_emoji_styles_links_and_wraps() {
    let mut src = new_native(12, 80, 2000);
    src.process_bytes(b"\x1b[?2027h");
    for i in 0..120 {
        let line = match i % 6 {
            0 => format!("job {i:05} plain ascii log line\r\n"),
            1 => format!(
                "\x1b[38;2;{};{};200mjob {i:05} styled\x1b[m\r\n",
                i % 255,
                (i * 3) % 255
            ),
            2 => format!("job {i:05} 漢字画像認識 テスト\r\n"),
            3 => format!("job {i:05} 👨‍👨‍👧‍👦 👩🏽‍🚀 🏳️‍🌈 ❤️‍🔥\r\n"),
            4 => format!("col1\tcol2\tjob {i:05}\r\n"),
            _ => format!(
                "\x1b]8;;https://example.test/{i}\x1b\\link-{i}\x1b]8;;\x1b\\ {}\r\n",
                "W".repeat(95)
            ),
        };
        src.process_bytes(line.as_bytes());
    }

    let mut vp = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    let snap_bytes = export_snapshot(&src);

    let mut dst = new_native(12, 80, 2000);
    dst.process_bytes(&vp);
    let mut decoded = TerminalHistorySnapshot::decode(&snap_bytes).unwrap();
    let prepended = dst.prepend_history_snapshot(&mut decoded, None).unwrap();
    assert_eq!(prepended, src.total_scrollback_rows());
    assert!(decoded.is_empty());
    assert_eq!(
        src.export_text(0, src.total_text_lines()),
        dst.export_text(0, dst.total_text_lines())
    );
    assert_eq!(src.snapshot(), dst.snapshot());
}

#[test]
fn incremental_sliced_prepend_matches_atomic_prepend_even_with_live_scroll() {
    let mut src = new_native(10, 60, 500);
    for i in 0..250 {
        let line = format!("\x1b[3{}mjob {i:04} 漢字 🚀\x1b[m\r\n", i % 7);
        src.process_bytes(line.as_bytes());
    }
    let mut vp = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    let snap_bytes = export_snapshot(&src);

    let mut dst = new_native(10, 60, 500);
    dst.process_bytes(&vp);
    // Simulate live output scrolling while Phase 2 history arrives.
    src.process_bytes(b"live-after-1\r\nlive-after-2\r\n");
    dst.process_bytes(b"live-after-1\r\nlive-after-2\r\n");

    let mut decoded = TerminalHistorySnapshot::decode(&snap_bytes).unwrap();
    let mut steps = 0usize;
    let mut total_prepended = 0usize;
    while !decoded.is_empty() {
        let n = dst
            .prepend_history_snapshot(&mut decoded, Some(15))
            .unwrap();
        assert!(n > 0);
        total_prepended += n;
        steps += 1;
        // Live scrolling between hydration slices must preserve chronological order.
        if steps == 3 {
            src.process_bytes(b"mid-hydration-line\r\n");
            dst.process_bytes(b"mid-hydration-line\r\n");
        }
    }
    assert!(steps > 5, "expected multiple bounded slices, got {steps}");
    assert!(total_prepended > 200);
    assert_eq!(
        src.export_text(0, src.total_text_lines()),
        dst.export_text(0, dst.total_text_lines())
    );
}

#[test]
fn dictionary_merge_preserves_existing_live_packed_emoji_rows() {
    let mut src = new_native(6, 50, 200);
    src.process_bytes(b"\x1b[?2027h");
    for i in 0..30 {
        src.process_bytes(format!("hist {i:02} 👨‍👨‍👧‍👦 👩🏽‍🚀 🏳️‍🌈\r\n").as_bytes());
    }
    let mut vp = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    let snap_bytes = export_snapshot(&src);

    let mut dst = new_native(6, 50, 200);
    dst.process_bytes(&vp);
    // Scroll DIFFERENT emoji into `dst`'s dictionary BEFORE prepending `snap_bytes`.
    for i in 0..10 {
        let line = format!("live {i:02} 🧑🏻‍💻 👨🏽‍🍳 👨🏻‍🚒\r\n");
        src.process_bytes(line.as_bytes());
        dst.process_bytes(line.as_bytes());
    }

    let mut decoded = TerminalHistorySnapshot::decode(&snap_bytes).unwrap();
    dst.prepend_history_snapshot(&mut decoded, None).unwrap();
    assert_eq!(
        src.export_text(0, src.total_text_lines()),
        dst.export_text(0, dst.total_text_lines())
    );
}

#[cfg(feature = "terminal-core-images")]
#[test]
fn viewport_and_history_snapshot_decline_screens_with_images_even_at_empty_scrollback() {
    let mut screen = new_native(6, 30, 100);
    screen.process_bytes(b"\x1b_Ga=T,f=24,s=1,v=1,t=d,i=7,c=2,r=2,q=2;gICA\x1b\\");
    assert!(screen.has_images());
    assert_eq!(screen.total_scrollback_rows(), 0);

    let mut vp = Vec::new();
    assert!(!screen.write_viewport_replay_bytes(&mut vp).unwrap());
    assert!(vp.is_empty());

    let mut hist = Vec::new();
    assert!(!screen.write_history_snapshot(&mut hist).unwrap());
    assert!(hist.is_empty());
}

/// Hostile `TLNH` payloads (including every `review_hostile` case) must be rejected cleanly
/// with an error and must never panic or inject control characters into rendered or exported
/// text.
#[test]
fn hostile_payloads_are_rejected_without_panicking_or_leaking_controls() {
    // 1. Plain full row whose text is longer than the grid is wide (`tlnh-full-overlong`).
    let mut long = vec![ROW_FULL_PLAIN];
    long.extend_from_slice(&40u16.to_le_bytes());
    long.extend_from_slice(&100u32.to_le_bytes());
    long.extend(std::iter::repeat_n(b'a', 100));

    // 2. Packed row of 40 codes naming a glyph flagged as wide (`tlnh-packed-wide`).
    let mut packed_wide = vec![ROW_PACKED];
    packed_wide.extend_from_slice(&40u16.to_le_bytes());
    packed_wide.extend_from_slice(&40u16.to_le_bytes());
    packed_wide.extend(std::iter::repeat_n(128u8, 40));

    // 3. Control characters including ESC/BEL stored as cell text (`tlnh-control-chars`).
    let mut esc = vec![ROW_FULL_PLAIN];
    esc.extend_from_slice(&9u16.to_le_bytes());
    esc.extend_from_slice(&9u32.to_le_bytes());
    esc.extend_from_slice(b"\x1b]0;pwn\x07A");

    // 4. UTF-8 byte count == used while char count < used (would panic UTF-8 slicing).
    let mut utf8_mismatch = vec![ROW_FULL_PLAIN];
    utf8_mismatch.extend_from_slice(&3u16.to_le_bytes());
    utf8_mismatch.extend_from_slice(&3u32.to_le_bytes());
    utf8_mismatch.extend_from_slice("éa".as_bytes());

    // 5. Continuation NUL at column 0 or after ASCII.
    let mut bad_cont_0 = vec![ROW_FULL_PLAIN];
    bad_cont_0.extend_from_slice(&1u16.to_le_bytes());
    bad_cont_0.extend_from_slice(&1u32.to_le_bytes());
    bad_cont_0.push(0);

    let mut bad_cont_ascii = vec![ROW_FULL_PLAIN];
    bad_cont_ascii.extend_from_slice(&2u16.to_le_bytes());
    bad_cont_ascii.extend_from_slice(&2u32.to_le_bytes());
    bad_cont_ascii.extend_from_slice(b"a\0");

    // 6. C1 control character (U+009B CSI) in cell text.
    let mut c1_ctrl = vec![ROW_FULL_PLAIN];
    c1_ctrl.extend_from_slice(&1u16.to_le_bytes());
    let c1_bytes = "\u{009b}".as_bytes();
    c1_ctrl.extend_from_slice(&(c1_bytes.len() as u32).to_le_bytes());
    c1_ctrl.extend_from_slice(c1_bytes);

    // 7. Claimed huge table counts in a tiny payload (allocation amplification guard).
    let mut amp_styles = b"TLNH\x01\x00".to_vec();
    amp_styles.extend_from_slice(&40u16.to_le_bytes());
    amp_styles.extend_from_slice(&0u32.to_le_bytes());
    amp_styles.extend_from_slice(&50_000u32.to_le_bytes());

    // 8. Wrapped packed row (forbidden invariant).
    let mut wrapped_packed = vec![ROW_PACKED | ROW_WRAPPED_BIT];
    wrapped_packed.extend_from_slice(&1u16.to_le_bytes());
    wrapped_packed.extend_from_slice(&1u16.to_le_bytes());
    wrapped_packed.push(b'a');

    let cases: &[(&str, Vec<u8>)] = &[
        ("empty", Vec::new()),
        ("header-only", b"TLNH\x01\x00".to_vec()),
        (
            "bad-version",
            b"TLNH\x02\x00\x28\x00\x00\x00\x00\x00".to_vec(),
        ),
        ("tlnh-full-overlong", make_tlnh(40, &[], &[long])),
        (
            "tlnh-packed-wide",
            make_tlnh(
                40,
                &[(0, '漢', CellAttrs::WIDE_CHAR.bits())],
                &[packed_wide],
            ),
        ),
        ("tlnh-control-chars", make_tlnh(40, &[], &[esc])),
        (
            "utf8-char-vs-byte-mismatch",
            make_tlnh(40, &[], &[utf8_mismatch]),
        ),
        ("continuation-at-col-0", make_tlnh(40, &[], &[bad_cont_0])),
        (
            "continuation-after-ascii",
            make_tlnh(40, &[], &[bad_cont_ascii]),
        ),
        ("c1-control-char", make_tlnh(40, &[], &[c1_ctrl])),
        ("allocation-amplification", amp_styles),
        ("wrapped-packed", make_tlnh(40, &[], &[wrapped_packed])),
        // Trailing garbage after valid empty snapshot.
        ("trailing-bytes", {
            let mut v = make_tlnh(40, &[], &[]);
            v.push(0xAA);
            v
        }),
    ];

    for (name, payload) in cases {
        let res = catch_unwind(AssertUnwindSafe(|| {
            let mut dst = new_native(10, 40, 100);
            let err = TerminalHistorySnapshot::decode(payload)
                .and_then(|mut s| dst.prepend_history_snapshot(&mut s, None));
            assert!(err.is_err(), "hostile case {name} must be rejected");
            assert_eq!(dst.total_scrollback_rows(), 0);
        }));
        assert!(res.is_ok(), "hostile case {name} panicked");
    }
}

#[test]
fn column_width_mismatch_is_rejected_atomically() {
    let mut src = new_native(6, 50, 100);
    for i in 0..10 {
        src.process_bytes(format!("line {i}\r\n").as_bytes());
    }
    let snap = export_snapshot(&src);
    let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
    let mut narrower = new_native(6, 30, 100);
    assert!(
        narrower
            .prepend_history_snapshot(&mut decoded, None)
            .is_err()
    );
    assert_eq!(narrower.total_scrollback_rows(), 0);
}

#[test]
fn alt_screen_active_preserves_primary_scrollback_across_viewport_and_snapshot() {
    let mut src = new_native(8, 50, 200);
    for i in 0..40 {
        src.process_bytes(format!("\x1b[36mprimary {i:03} 漢字\x1b[m\r\n").as_bytes());
    }
    src.process_bytes(b"\x1b[?1049h\x1b[2;3HALT-UI-SCREEN\x1b[4;5Hstatus");
    assert!(src.is_alternate_screen());

    let mut vp = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    let snap = export_snapshot(&src);

    let mut dst = new_native(8, 50, 200);
    dst.process_bytes(&vp);
    assert!(dst.is_alternate_screen());
    assert_eq!(src.snapshot(), dst.snapshot());

    let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
    let prepended = dst.prepend_history_snapshot(&mut decoded, None).unwrap();
    assert!(prepended >= 30);
    assert!(dst.is_alternate_screen());
    assert_eq!(src.snapshot(), dst.snapshot());

    // Leaving alt screen must reveal the exact primary viewport AND primary scrollback.
    src.process_bytes(b"\x1b[?1049l");
    dst.process_bytes(b"\x1b[?1049l");
    assert!(!dst.is_alternate_screen());
    assert_eq!(src.snapshot(), dst.snapshot());
    assert_eq!(
        src.export_text(0, src.total_text_lines()),
        dst.export_text(0, dst.total_text_lines())
    );
}

#[test]
fn non_native_engines_report_unsupported_for_binary_history_snapshot() {
    let mut native = new_native(6, 40, 100);
    for i in 0..12 {
        native.process_bytes(format!("line {i}\r\n").as_bytes());
    }
    #[cfg_attr(
        not(any(feature = "terminal", feature = "terminal-ghostty")),
        allow(unused_variables)
    )]
    let snap = export_snapshot(&native);

    #[cfg(feature = "terminal")]
    {
        let mut alac = TerminalScreen::with_engine(TerminalEngineKind::Alacritty, 6, 40, 100);
        for i in 0..12 {
            alac.process_bytes(format!("line {i}\r\n").as_bytes());
        }
        let mut out = Vec::new();
        assert!(!alac.write_history_snapshot(&mut out).unwrap());
        assert!(out.is_empty());

        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        let err = alac
            .prepend_history_snapshot(&mut decoded, None)
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
    }

    #[cfg(feature = "terminal-ghostty")]
    {
        let mut ghostty = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, 6, 40, 100);
        for i in 0..12 {
            ghostty.process_bytes(format!("line {i}\r\n").as_bytes());
        }
        let mut out = Vec::new();
        assert!(!ghostty.write_history_snapshot(&mut out).unwrap());
        assert!(out.is_empty());

        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        let err = ghostty
            .prepend_history_snapshot(&mut decoded, None)
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
    }
}

/// Deterministic mutation and random-input fuzz test exercising decode -> prepend -> export ->
/// scroll -> resize -> replay under `catch_unwind`.
#[test]
fn deterministic_fuzz_never_panics_or_leaks_control_chars() {
    let mut src = new_native(8, 40, 200);
    src.process_bytes(b"\x1b[?2027h");
    for i in 0..24 {
        let line = match i % 4 {
            0 => format!("job {i:03} plain\r\n"),
            1 => format!("\x1b[32mjob {i:03} 漢字\x1b[m\r\n"),
            2 => format!("job {i:03} 👨‍👨‍👧‍👦 😀\r\n"),
            _ => format!("\x1b]8;;https://a.test/{i}\x1b\\h{i}\x1b]8;;\x1b\\\r\n"),
        };
        src.process_bytes(line.as_bytes());
    }
    let seed_snap = export_snapshot(&src);

    let mut state: u64 = 0x5EED_CAFE_1234_5678;
    let mut next_u64 = || -> u64 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    let check_payload = |payload: &[u8]| {
        let res = catch_unwind(AssertUnwindSafe(|| {
            let Ok(mut snap) = TerminalHistorySnapshot::decode(payload) else {
                return;
            };
            let mut dst = new_native(8, 40, 200);
            if dst.prepend_history_snapshot(&mut snap, None).is_err() {
                return;
            }
            let text = dst.export_text(0, dst.total_text_lines());
            for ch in text.chars() {
                assert!(
                    ch == '\n' || ch == '\t' || !ch.is_control(),
                    "control char {ch:?} leaked into export_text"
                );
            }
            dst.set_scrollback(1);
            let frame = dst.capture_frame();
            assert_eq!(frame.width, 40);
            let rendered = dst.snapshot();
            for line in rendered.lines() {
                assert!(
                    line.width() <= 40,
                    "rendered line exceeded 40 display columns: {line:?}"
                );
            }
            for ch in rendered.chars() {
                assert!(
                    ch == '\n' || ch == '\t' || !ch.is_control(),
                    "control char {ch:?} leaked into snapshot"
                );
            }
            dst.resize(6, 25);
            let _ = dst.export_replay_bytes();
        }));
        assert!(res.is_ok(), "fuzzed payload panicked");
    };

    // 1,500 mutations of a valid snapshot (bit flips, truncations, splices, byte overwrites).
    for i in 0..1500 {
        let mut mutated = seed_snap.clone();
        match i % 4 {
            0 => {
                let cut = (next_u64() as usize) % (mutated.len() + 1);
                mutated.truncate(cut);
            }
            1 => {
                let flips = 1 + (next_u64() as usize) % 6;
                for _ in 0..flips {
                    let pos = (next_u64() as usize) % mutated.len();
                    mutated[pos] ^= 1u8 << ((next_u64() as u8) & 7);
                }
            }
            2 => {
                let pos = (next_u64() as usize) % mutated.len();
                mutated[pos] = (next_u64() & 0xff) as u8;
            }
            _ => {
                let pos = (next_u64() as usize) % mutated.len();
                let extra = (next_u64() & 0xff) as u8;
                mutated.insert(pos, extra);
            }
        }
        check_payload(&mutated);
    }

    // 500 random payloads prefixed with valid TLNH v1 headers.
    for _ in 0..500 {
        let len = (next_u64() as usize) % 256;
        let mut buf = b"TLNH\x01\x00".to_vec();
        buf.extend_from_slice(&40u16.to_le_bytes());
        for _ in 0..len {
            buf.push((next_u64() & 0xff) as u8);
        }
        check_payload(&buf);
    }
}

#[test]
fn dense_palette_and_long_combining_round_trip() {
    // Exceed Native's 16-entry runtime style interner so many distinct `Rc<Style>` allocations
    // hold identical 256-color values, plus a cell with 100 combining marks.
    let mut src = new_native(6, 120, 2_000);
    for row in 0..2_000u32 {
        let mut line = String::with_capacity(600);
        for c in 0..40u32 {
            let color = 16 + ((row + c * 7) % 216);
            line.push_str(&format!("\x1b[38;5;{color}m{:02}", (row + c) % 100));
        }
        line.push_str("\x1b[0m\r\n");
        src.process_bytes(line.as_bytes());
    }
    let long_marks = format!("a{}z\r\n\r\n\r\n\r\n\r\n\r\n", "\u{0301}".repeat(100));
    src.process_bytes(long_marks.as_bytes());

    let mut vp = Vec::new();
    let mut snap = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    assert!(src.write_history_snapshot(&mut snap).unwrap());

    let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
    let mut dst = new_native(6, 120, 2_000);
    dst.process_bytes(&vp);
    dst.prepend_history_snapshot(&mut decoded, None).unwrap();
    assert_eq!(
        dst.export_text(0, dst.total_text_lines()),
        src.export_text(0, src.total_text_lines())
    );
    assert_eq!(dst.capture_frame(), src.capture_frame());
}

#[test]
fn encoder_returns_false_without_writing_when_style_cap_exceeded() {
    let mut src = new_native(4, 120, 2_000);
    // 660 rows * 100 unique truecolor RGB pens = 66,000 genuinely distinct styles (> MAX_STYLES).
    for row in 0..660u32 {
        let mut line = String::with_capacity(2048);
        for c in 0..100u32 {
            let id = row * 100 + c;
            let r = (id & 0xff) as u8;
            let g = ((id >> 8) & 0xff) as u8;
            let b = ((id >> 16) & 0xff) as u8;
            line.push_str(&format!("\x1b[38;2;{r};{g};{b}mx"));
        }
        line.push_str("\x1b[0m\r\n");
        src.process_bytes(line.as_bytes());
    }
    src.process_bytes(b"\r\n\r\n\r\n\r\n");
    let mut buf = Vec::new();
    assert!(!src.write_history_snapshot(&mut buf).unwrap());
    assert!(buf.is_empty());
}

#[test]
fn hostile_cell_width_mismatches_are_rejected() {
    let wide_bit = CellAttrs::WIDE_CHAR.bits();
    let spacer_bit = CellAttrs::WIDE_CHAR_SPACER.bits();
    let leading_bit = CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();

    type RunSpec = (u16, u16, u16, u32);

    // Helper to build a TLNH v1 payload with optional styles, dict, bases, and rows.
    let build = |cols: u16,
                 styles: &[&[char]],
                 dict: &[(u8, char, u16, u32)],
                 bases: &[(&str, &[RunSpec])],
                 rows: &[Vec<u8>]|
     -> Vec<u8> {
        let mut b = b"TLNH\x01\x00".to_vec();
        b.extend_from_slice(&cols.to_le_bytes());
        b.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        b.extend_from_slice(&(styles.len() as u32).to_le_bytes());
        for comb in styles {
            b.push(0); // fg = Foreground
            b.push(1); // bg = Background
            b.push(0); // underline = None
            b.extend_from_slice(&0u32.to_le_bytes()); // link len
            b.extend_from_slice(&(comb.len() as u16).to_le_bytes());
            for &c in *comb {
                b.extend_from_slice(&(c as u32).to_le_bytes());
            }
        }
        b.push(dict.len() as u8);
        for &(slot, c, flags, style_id) in dict {
            b.push(slot);
            b.extend_from_slice(&(c as u32).to_le_bytes());
            b.extend_from_slice(&flags.to_le_bytes());
            b.extend_from_slice(&style_id.to_le_bytes());
        }
        b.extend_from_slice(&(bases.len() as u32).to_le_bytes());
        for &(text, runs) in bases {
            b.extend_from_slice(&(text.len() as u32).to_le_bytes());
            b.extend_from_slice(text.as_bytes());
            b.extend_from_slice(&(runs.len() as u16).to_le_bytes());
            for &(start, end, flags, style_id) in runs {
                b.extend_from_slice(&start.to_le_bytes());
                b.extend_from_slice(&end.to_le_bytes());
                b.extend_from_slice(&flags.to_le_bytes());
                b.extend_from_slice(&style_id.to_le_bytes());
            }
        }
        for row in rows {
            b.extend_from_slice(row);
        }
        b
    };

    let full_plain = |text: &str| -> Vec<u8> {
        let mut r = vec![ROW_FULL_PLAIN];
        r.extend_from_slice(&(text.chars().count() as u16).to_le_bytes());
        r.extend_from_slice(&(text.len() as u32).to_le_bytes());
        r.extend_from_slice(text.as_bytes());
        r
    };

    let full_styled = |text: &str, runs: &[(u16, u16, u16, u32)]| -> Vec<u8> {
        let mut r = vec![ROW_FULL_STYLED];
        r.extend_from_slice(&(text.chars().count() as u16).to_le_bytes());
        r.extend_from_slice(&(text.len() as u32).to_le_bytes());
        r.extend_from_slice(text.as_bytes());
        r.extend_from_slice(&(runs.len() as u16).to_le_bytes());
        for &(start, end, flags, style_id) in runs {
            r.extend_from_slice(&start.to_le_bytes());
            r.extend_from_slice(&end.to_le_bytes());
            r.extend_from_slice(&flags.to_le_bytes());
            r.extend_from_slice(&style_id.to_le_bytes());
        }
        r
    };

    let patch_unicode = |used: u16, base_idx: u32, col: u16, ch: char| -> Vec<u8> {
        let mut r = vec![ROW_PATCH_UNICODE];
        r.extend_from_slice(&used.to_le_bytes());
        r.extend_from_slice(&base_idx.to_le_bytes());
        r.push(1);
        r.extend_from_slice(&col.to_le_bytes());
        r.extend_from_slice(&(ch as u32).to_le_bytes());
        r
    };

    // 1. 40 wide chars without CONTINUATION (would render 80 columns in a 40-column grid).
    let han40 = "漢".repeat(40);
    // 2. Wide char at the last column without CONTINUATION.
    let han_last = format!("{}漢", "a".repeat(39));
    // 3. CONTINUATION after narrow non-ASCII lead (`é\0`).
    let narrow_cont = "é\0".to_string();
    // 4. ASCII cells carrying WIDE_CHAR, WIDE_CHAR_SPACER, or LEADING_WIDE_CHAR_SPACER.
    let ascii_wide_run = full_styled("a b", &[(0, 1, wide_bit, 0), (1, 2, spacer_bit, 0)]);
    let ascii_spacer_run = full_styled("abc", &[(0, 1, spacer_bit, 0)]);
    let ascii_leading_bad_col = full_styled("   ", &[(0, 1, leading_bit, 0)]);
    let ascii_leading_bad_char =
        full_styled(&format!("{}x", " ".repeat(39)), &[(39, 40, leading_bit, 0)]);
    // 5. Unicode patch placing a wide char onto a narrow ASCII base cell.
    let patch_wide_on_ascii = patch_unicode(10, 0, 3, '漢');
    let patch_emoji_on_ascii = patch_unicode(10, 0, 3, '😀');
    // 6. Unicode patch placing a narrow non-ASCII char onto a wide base cell.
    let patch_narrow_on_wide = patch_unicode(4, 0, 0, 'é');
    // 7. Dictionary glyphs with mismatched width flags.
    // 8. Non-joining printable text smuggled inside combining marks.
    let smuggled_comb_row = full_styled("a", &[(0, 1, 0, 1)]);

    let cases: &[(&str, Vec<u8>)] = &[
        (
            "han-x40-no-continuation",
            build(40, &[], &[], &[], &[full_plain(&han40)]),
        ),
        (
            "han-at-final-col",
            build(40, &[], &[], &[], &[full_plain(&han_last)]),
        ),
        (
            "continuation-after-narrow-e-acute",
            build(40, &[], &[], &[], &[full_plain(&narrow_cont)]),
        ),
        (
            "run-wide-on-ascii",
            build(40, &[], &[], &[], &[ascii_wide_run]),
        ),
        (
            "run-spacer-on-ascii",
            build(40, &[], &[], &[], &[ascii_spacer_run]),
        ),
        (
            "run-leading-spacer-wrong-col",
            build(40, &[], &[], &[], &[ascii_leading_bad_col]),
        ),
        (
            "run-leading-spacer-non-space",
            build(40, &[], &[], &[], &[ascii_leading_bad_char]),
        ),
        (
            "patch-unicode-han-on-ascii-base",
            build(40, &[], &[], &[("0123456789", &[])], &[patch_wide_on_ascii]),
        ),
        (
            "patch-unicode-emoji-on-ascii-base",
            build(
                40,
                &[],
                &[],
                &[("0123456789", &[])],
                &[patch_emoji_on_ascii],
            ),
        ),
        (
            "patch-unicode-narrow-on-wide-base",
            build(40, &[], &[], &[("漢\0ab", &[])], &[patch_narrow_on_wide]),
        ),
        (
            "dict-narrow-marked-wide",
            build(40, &[], &[(0, 'é', wide_bit, 0)], &[], &[]),
        ),
        (
            "dict-wide-marked-narrow",
            build(40, &[], &[(0, '漢', 0, 0)], &[], &[]),
        ),
        (
            "combining-smuggles-printable-ascii",
            build(
                40,
                &[&['A', 'B', 'C']],
                &[],
                &[],
                std::slice::from_ref(&smuggled_comb_row),
            ),
        ),
        (
            "combining-smuggles-wide-cjk",
            build(40, &[&['漢']], &[], &[], &[smuggled_comb_row]),
        ),
    ];

    for (name, payload) in cases {
        let err = TerminalHistorySnapshot::decode(payload);
        assert!(err.is_err(), "width-mismatch case {name} must be rejected");
    }
}

#[test]
fn valid_clustered_keycap_variation_regional_and_leading_spacer_round_trip() {
    let mut src = new_native(4, 15, 200);
    // Exercise mode 2027 ON and OFF: VS16 widening, VS15 narrowing, keycap on ASCII base,
    // lone and paired regional indicators, ZWJ emoji, tab over spacer, and leading wrap spacer.
    let inputs: &[&[u8]] = &[
        b"\x1b[?2027h1\xef\xb8\x8f\xe2\x83\xa3 \xe2\x9d\xa4\xef\xb8\x8f \xe2\x8c\x9a\xef\xb8\x8e \xf0\x9f\x87\xba\xf0\x9f\x87\xb8 \xf0\x9f\x87\xb5X\r\n",
        b"\x1b[?2027l\xe2\x9d\xa4\xef\xb8\x8f \xe2\x8c\x9a\xef\xb8\x8e \xf0\x9f\x87\xb5X\r\n",
        // Wide char wrapping at col 14 -> writes LEADING_WIDE_CHAR_SPACER at col 14.
        b"\x1b[?2027h0123456789abcd\xe6\xbc\xa2\r\n",
        // Tab overwriting a wide spacer (`\xe4\xba\xac` + backspace + tab).
        b"\xe4\xba\xac\x08\tZ\r\n",
        b"tail-1\r\ntail-2\r\ntail-3\r\ntail-4\r\n",
    ];
    for bytes in inputs {
        src.process_bytes(bytes);
    }

    let mut vp = Vec::new();
    let mut snap = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    assert!(src.write_history_snapshot(&mut snap).unwrap());

    let mut dst_vt = new_native(4, 15, 200);
    dst_vt.process_bytes(&src.export_replay_bytes());

    let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
    let mut dst = new_native(4, 15, 200);
    dst.process_bytes(&vp);
    dst.prepend_history_snapshot(&mut decoded, None).unwrap();
    assert_eq!(
        dst.export_text(0, dst.total_text_lines()),
        src.export_text(0, src.total_text_lines())
    );
    assert_eq!(dst.export_replay_bytes(), dst_vt.export_replay_bytes());
    for offset in 0..=src.total_scrollback_rows() {
        src.set_scrollback(offset);
        dst.set_scrollback(offset);
        assert_eq!(dst.capture_frame(), src.capture_frame(), "offset {offset}");
    }
}

#[test]
fn history_clear_epoch_bumps_on_ed3_even_when_empty_and_on_ris() {
    let mut s = new_native(4, 20, 100);
    let e0 = s.history_clear_epoch();
    // Normal printing/scrolling does not bump the clear epoch.
    s.process_bytes(b"a\r\nb\r\nc\r\nd\r\ne\r\n");
    assert_eq!(s.history_clear_epoch(), e0);
    // CSI 3 J on non-empty scrollback bumps it.
    s.process_bytes(b"\x1b[3J");
    let e1 = s.history_clear_epoch();
    assert_eq!(e1, e0 + 1);
    assert_eq!(s.total_scrollback_rows(), 0);
    // CSI 3 J when scrollback is ALREADY empty still bumps it (the viewport-first gap).
    s.process_bytes(b"\x1b[3J");
    let e2 = s.history_clear_epoch();
    assert_eq!(e2, e1 + 1);
    // CSI 3 J on the alternate screen does NOT bump primary's clear epoch.
    s.process_bytes(b"\x1b[?1049h\x1b[3J\x1b[?1049l");
    assert_eq!(s.history_clear_epoch(), e2);
    // In-band RIS (`ESC c`) bumps it.
    s.process_bytes(b"\x1bc");
    let e3 = s.history_clear_epoch();
    assert_eq!(e3, e2 + 1);
    // Programmatic `TerminalScreen::reset()` bumps it.
    s.reset();
    assert_eq!(s.history_clear_epoch(), e3 + 1);
}

#[test]
fn prepend_shifts_semantic_marks_prompt_and_survives_resize() {
    // Reproduces B1: live OSC 133 marks and an active prompt recorded between Phase 1 viewport
    // replay and Phase 2 history prepend must shift by the prepended row count (and bump
    // `history_epoch`) so prompt jumps and resize `clear_prompt` match a continuous screen.
    let mut src = new_native(5, 30, 200);
    for i in 0..40 {
        src.process_bytes(format!("hist {i:03}\r\n").as_bytes());
    }
    let mut vp = Vec::new();
    let mut snap = Vec::new();
    assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
    assert!(src.write_history_snapshot(&mut snap).unwrap());

    let mut dst = new_native(5, 30, 200);
    dst.process_bytes(&vp);

    let live = b"out\r\n\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07file\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07";
    src.process_bytes(live);
    dst.process_bytes(live);

    let epoch_before = dst.scrollback_lineage().history_epoch;
    let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
    let mut total_prepended = 0;
    while !decoded.is_empty() {
        total_prepended += dst
            .prepend_history_snapshot(&mut decoded, Some(10))
            .unwrap();
    }
    assert!(total_prepended > 0);
    assert_ne!(
        dst.scrollback_lineage().history_epoch,
        epoch_before,
        "prepend must bump history_epoch when absolute line indices shift"
    );
    assert_eq!(
        dst.semantic_marks(),
        src.semantic_marks(),
        "semantic marks recorded before prepend must match continuous screen"
    );

    // Resize with default `prompt_redraw_on_resize = true`: stale `active_prompt_mark`
    // previously caused `clear_prompt` to wipe 33 history rows plus visible output.
    src.resize(4, 30);
    dst.resize(4, 30);
    assert_eq!(
        dst.export_text(0, dst.total_text_lines()),
        src.export_text(0, src.total_text_lines()),
        "resize after prepend with active OSC 133 prompt must preserve history"
    );
    assert_eq!(dst.semantic_marks(), src.semantic_marks());
}

#[test]
fn size_gate_picks_vt_for_non_repetitive_han_and_latin_and_tlnh_for_dense_wide_emoji() {
    // Non-repetitive Han: TLVH avoids the +34% NUL-continuation overhead of TLNH.
    let mut han = new_native(24, 120, 2000);
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        state
    };
    for i in 0..400 {
        let mut line = format!("job {i:05} ");
        for _ in 0..48 {
            let cp = 0x4E00 + (next() % (0x9FFF - 0x4E00)) as u32;
            line.push(char::from_u32(cp).unwrap());
        }
        line.push_str("\r\n");
        han.process_bytes(line.as_bytes());
    }
    let han_snap = export_snapshot(&han);
    let han_full_vt = han.export_replay_bytes();
    assert_eq!(
        &han_snap[..4],
        b"TLVH",
        "non-repetitive Han must pick compact VT history (TLVH)"
    );
    assert!(
        han_snap.len() <= han_full_vt.len(),
        "Han TLVH ({}) must not exceed full VT replay ({})",
        han_snap.len(),
        han_full_vt.len()
    );
    let mut han_vp = Vec::new();
    assert!(han.write_viewport_replay_bytes(&mut han_vp).unwrap());
    let mut han_dst = new_native(24, 120, 2000);
    han_dst.process_bytes(&han_vp);
    let mut han_dec = TerminalHistorySnapshot::decode(&han_snap).unwrap();
    han_dst
        .prepend_history_snapshot(&mut han_dec, None)
        .unwrap();
    let mut han_ref = new_native(24, 120, 2000);
    han_ref.process_bytes(&han_full_vt);
    assert_eq!(
        han_dst.export_text(0, han_dst.total_text_lines()),
        han.export_text(0, han.total_text_lines())
    );
    assert_eq!(han_dst.export_replay_bytes(), han_ref.export_replay_bytes());

    // Non-repetitive Latin: TLVH avoids TLNH row-header overhead.
    let alphabet: Vec<char> = "aüšłêßéź".chars().collect();
    let mut latin = new_native(24, 120, 2000);
    for i in 0..400 {
        let mut line = format!("job {i:05} ");
        for _ in 0..77 {
            line.push(alphabet[(next() as usize) % alphabet.len()]);
        }
        line.push_str("\r\n");
        latin.process_bytes(line.as_bytes());
    }
    let latin_snap = export_snapshot(&latin);
    let latin_full_vt = latin.export_replay_bytes();
    assert_eq!(
        &latin_snap[..4],
        b"TLVH",
        "non-repetitive Latin must pick compact VT history (TLVH)"
    );
    assert!(latin_snap.len() <= latin_full_vt.len());
    let mut latin_vp = Vec::new();
    assert!(latin.write_viewport_replay_bytes(&mut latin_vp).unwrap());
    let mut latin_dst = new_native(24, 120, 2000);
    latin_dst.process_bytes(&latin_vp);
    let mut latin_dec = TerminalHistorySnapshot::decode(&latin_snap).unwrap();
    latin_dst
        .prepend_history_snapshot(&mut latin_dec, None)
        .unwrap();
    let mut latin_ref = new_native(24, 120, 2000);
    latin_ref.process_bytes(&latin_full_vt);
    assert_eq!(
        latin_dst.export_replay_bytes(),
        latin_ref.export_replay_bytes()
    );

    // Dense SGR: TLNH must still win dramatically.
    let mut dense = new_native(24, 120, 2000);
    for i in 0..400 {
        let mut line = format!("job {i:05} ");
        for c in 0..90 {
            line.push_str(&format!("\x1b[3{}mx", c % 7));
        }
        line.push_str("\x1b[m\r\n");
        dense.process_bytes(line.as_bytes());
    }
    let dense_snap = export_snapshot(&dense);
    let dense_full_vt = dense.export_replay_bytes();
    assert_eq!(
        &dense_snap[..4],
        b"TLNH",
        "dense SGR must stay on binary TLNH"
    );
    assert!(
        dense_snap.len() * 10 < dense_full_vt.len(),
        "dense TLNH ({}) must be >10x smaller than VT ({})",
        dense_snap.len(),
        dense_full_vt.len()
    );

    // Repetitive wide CJK: TLNH packed/patch must still win.
    let mut wide = new_native(24, 120, 2000);
    for i in 0..400 {
        let line = format!("job {i:05} {}\r\n", "漢字画像認識".repeat(8));
        wide.process_bytes(line.as_bytes());
    }
    let wide_snap = export_snapshot(&wide);
    let wide_full_vt = wide.export_replay_bytes();
    assert_eq!(
        &wide_snap[..4],
        b"TLNH",
        "repetitive wide must stay on TLNH"
    );
    assert!(wide_snap.len() * 4 < wide_full_vt.len());

    // Emoji with DEC 2027: TLNH packed must still win.
    let mut emoji = new_native(24, 120, 2000);
    emoji.process_bytes(b"\x1b[?2027h");
    let units = [
        "👨\u{200d}👨\u{200d}👧\u{200d}👦",
        "👩🏽\u{200d}🚀",
        "🏳️\u{200d}🌈",
        "🇲🇽",
        "😀",
    ];
    for i in 0..400 {
        let mut line = format!("job {i:05} ");
        for j in 0..10 {
            if j > 0 {
                line.push(' ');
            }
            line.push_str(units[(next() as usize) % units.len()]);
        }
        line.push_str("\r\n");
        emoji.process_bytes(line.as_bytes());
    }
    let emoji_snap = export_snapshot(&emoji);
    let emoji_full_vt = emoji.export_replay_bytes();
    assert_eq!(&emoji_snap[..4], b"TLNH", "emoji must stay on TLNH");
    assert!(emoji_snap.len() * 2 < emoji_full_vt.len());
}

#[test]
fn tlvh_round_trip_handles_wrapped_last_row_leading_spacer_colors_links_and_alt_screen() {
    // Narrow 10-column screen so soft wraps and leading wide spacers land directly on the
    // boundary between the last history row and viewport row 0.
    for &(case_name, payload) in &[
        (
            "soft-wrap-last-history",
            "0123456789abcdefghij0123456789klmnopqrst0123456789uvwx".as_bytes(),
        ),
        (
            "leading-wide-spacer-boundary",
            "012345678界012345678界012345678界012345678界".as_bytes(),
        ),
        (
            "erased-colored-continuation-at-history-boundary",
            "012345678\x1b[44m界\x1b[m\r\x1b[K\r\nnext\r\nlast".as_bytes(),
        ),
        (
            "erased-padded-continuation-in-history",
            "012345678界\r\x1b[K\r\nnext\r\nlast\r\nvisible".as_bytes(),
        ),
        (
            "colored-soft-wrap-and-link",
            b"\x1b[41m0123456789\x1b[44mabcdefghij\x1b[m\x1b]8;;https://example.test\x1b\\link-text-wraps-here\x1b]8;;\x1b\\\r\nline2\r\nline3\r\nline4",
        ),
        (
            "alt-screen-primary-history",
            b"plain-hist-0\r\nplain-hist-1\r\nplain-hist-2\r\nplain-hist-3\r\nplain-hist-4\r\n\x1b[?1049halt-view",
        ),
    ] {
        let mut src = new_native(3, 10, 200);
        src.process_bytes(payload);
        let mut vp = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());

        // Force a TLVH payload directly via `write_history_repaint` so every edge case is
        // explicitly exercised through the TLVH encoder/decoder even on short grids.
        let snap = export_snapshot(&src);
        let tlvh = if &snap[..4] == b"TLVH" {
            snap
        } else {
            // Directly invoke the primary history VT writer through the Native engine.
            #[allow(unreachable_patterns)]
            let native = match &src.engine {
                crate::widgets::terminal::screen::engine::Engine::Native(native) => native,
                _ => unreachable!(),
            };
            native.vt_history_bytes().unwrap()
        };

        let mut dst = new_native(3, 10, 200);
        dst.process_bytes(&vp);
        let mut decoded = TerminalHistorySnapshot::decode(&tlvh)
            .unwrap_or_else(|e| panic!("{case_name}: TLVH decode failed: {e}"));
        dst.prepend_history_snapshot(&mut decoded, None).unwrap();
        let mut full_ref = new_native(3, 10, 200);
        full_ref.process_bytes(&src.export_replay_bytes());
        assert_eq!(
            dst.export_text(0, dst.total_text_lines()),
            src.export_text(0, src.total_text_lines()),
            "{case_name}: TLVH round-trip text mismatch"
        );
        assert_eq!(
            dst.export_replay_bytes(),
            full_ref.export_replay_bytes(),
            "{case_name}: TLVH round-trip replay mismatch"
        );
    }
}

#[test]
fn hostile_tlvh_payloads_are_rejected_cleanly() {
    let make = |version: u8, flags: u8, cols: u16, rows: u32, body: &[u8]| {
        let mut b = Vec::new();
        b.extend_from_slice(VT_HISTORY_MAGIC);
        b.push(version);
        b.push(flags);
        b.extend_from_slice(&cols.to_le_bytes());
        b.extend_from_slice(&rows.to_le_bytes());
        b.extend_from_slice(body);
        b
    };
    let cases: &[(&str, Vec<u8>)] = &[
        ("bad-version", make(2, 0, 80, 0, b"")),
        ("non-zero-flags", make(1, 1, 80, 0, b"")),
        ("zero-cols", make(1, 0, 0, 0, b"")),
        ("huge-cols", make(1, 0, 5000, 0, b"")),
        ("huge-rows", make(1, 0, 80, 300_000, b"x")),
        ("empty-with-trailing", make(1, 0, 80, 0, b"x")),
        ("truncated-body", make(1, 0, 80, 10, b"abc")),
        ("too-few-rows", make(1, 0, 80, 3, b"one\r\ntwo\r\n")),
        ("too-many-rows", make(1, 0, 80, 1, b"one\r\ntwo\r\n")),
        (
            "clears-history",
            make(1, 0, 80, 2, b"one\r\ntwo\r\n\x1b[3J"),
        ),
        (
            "leaves-alt-screen",
            make(1, 0, 80, 1, b"one\r\n\x1b[?1049h"),
        ),
        ("leaves-sync-open", make(1, 0, 80, 1, b"one\r\n\x1b[?2026h")),
    ];
    for (name, payload) in cases {
        let res = TerminalHistorySnapshot::decode(payload);
        assert!(
            res.is_err(),
            "hostile TLVH case `{name}` must be rejected, got {res:?}"
        );
    }
}
