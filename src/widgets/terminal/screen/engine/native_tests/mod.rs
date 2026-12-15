//! Integration with TerminalScreen, including replay across different engines.
mod control;
mod history;
mod parser;
mod snapshot;
use crate::{TerminalEngineKind, TerminalScreen};
use std::collections::VecDeque;
#[test]
fn variation_sequences_match_scalar_input_at_wrap_and_overwrite_boundaries() {
    let input = concat!(
        "\x1b[?2027h",
        "👩🏿‍🦯 👩🏿‍🦯 👩🏿‍🚀 👩🏿‍🚀\u{301} 👩🏿‍🦯 ",
        "\x1b[34m👩🏿‍🦯\x1b[m 👩🏿‍🦯 👨‍👨‍👧‍👦 👨‍👨‍👧‍👦 ",
        "x❤️‍🔥 🏳️‍🌈 👩‍⚕️ ❤︎ ➡️ 🏳️ ",
        "a♥️\u{200d}⚕️ 🇲🇽 漢字 ",
        "\r\x1b[31m ↔️ a️\u{200d} 🎨\x1b[m\r\n"
    )
    .repeat(6);
    for cols in [1, 2, 3, 5, 13, 30, 80] {
        let run = |read| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 5, cols, 100);
            for chunk in input.as_bytes().chunks(read) {
                s.process_bytes(chunk);
            }
            s.process_bytes(b"\x1b[2bX");
            (s.capture_frame(), s.export_replay_bytes())
        };
        let expected = run(1);
        for size in [128, 149, 257, input.len()] {
            assert_eq!(run(size), expected, "width {cols}, read {size}");
        }
    }
}
#[test]
fn archived_graphemes_survive_rollover_resize_and_mixed_styles() {
    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 72, 8);
    let mut expected = VecDeque::new();
    for i in 0..40 {
        let line = match i % 5 {
            0 => format!("{i} 👨‍👨‍👧‍👦 👩🏽‍🚀"),
            1 => format!("{i} 🇲🇽 😀"),
            2 => format!("{i} plain"),
            3 => format!("{i} e\u{301} 🇵X ✓文a\u{308} 🧑‍🚀"),
            _ if i % 10 == 4 => format!("{i} {}", "e\u{301}".repeat(64)),
            _ => format!("{i} 🏳️‍🌈"),
        };
        let sgr = if i % 7 == 0 { "\x1b[31m" } else { "" };
        let mode = if i % 10 == 8 { 'l' } else { 'h' };
        screen.process_bytes(format!("\x1b[?2027{mode}{sgr}{line}\x1b[m\r\n").as_bytes());
        expected.push_back(line);
        if expected.len() > 9 {
            expected.pop_front();
        }
    }
    // The same lone regional indicator occupies two columns on line 33
    // and one in scalar mode on line 38. Both share the same history.
    for (offset, x) in [(6, 7), (1, 6)] {
        screen.set_scrollback(offset);
        assert_eq!(screen.capture_frame().cell(x, 0).symbol, "X");
    }
    screen.set_scrollback(0);
    let text = expected.make_contiguous().join("\n");
    assert_eq!(screen.export_text(0, 9), text);
    let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 72, 8);
    restored.process_bytes(&screen.export_replay_bytes());
    assert_eq!(restored.export_text(0, 9), text);
    for width in [7, 72, 1, 72] {
        screen.resize(2, width);
        restored.resize(2, width);
        for offset in 0..=screen.total_scrollback_rows() {
            screen.set_scrollback(offset);
            restored.set_scrollback(offset);
            assert_eq!(screen.capture_frame(), restored.capture_frame());
        }
    }
}
