// Run with a bounded payload length so mutations explore tables and rows efficiently:
//   cargo +nightly fuzz run native_history_snapshot -- -max_len=65536
#![no_main]

use libfuzzer_sys::fuzz_target;
use tui_lipan::{TerminalEngineKind, TerminalHistorySnapshot, TerminalScreen};
use unicode_width::UnicodeWidthStr;

fuzz_target!(|data: &[u8]| {
    let Ok(mut snapshot) = TerminalHistorySnapshot::decode(data) else {
        return;
    };
    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 8, 40, 500);
    if screen
        .prepend_history_snapshot(&mut snapshot, None)
        .is_err()
    {
        return;
    }
    let text = screen.export_text(0, screen.total_text_lines());
    for ch in text.chars() {
        let cp = ch as u32;
        assert!(
            ch == '\n' || ch == '\t' || (cp >= 0x20 && cp != 0x7f && !(0x80..=0x9f).contains(&cp)),
            "control character {ch:?} leaked into exported text"
        );
    }
    screen.set_scrollback(1);
    let rendered = screen.snapshot();
    for line in rendered.lines() {
        assert!(
            line.width() <= 40,
            "rendered line exceeded 40 display columns: {line:?}"
        );
    }
    screen.resize(6, 25);
    let _ = screen.export_replay_bytes();
});
