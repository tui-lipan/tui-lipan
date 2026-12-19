//! Replay streams: terminal state written back out as VT bytes, for any engine.

pub(super) use lipan_vt::integration::replay::{
    write_cursor, write_dec_mode, write_grid_repaint, write_protection,
};
/// Only the suffix starting at the last ESC can still be open. Keep
/// resumable syntax, never a string payload or an executed C0 control.
#[derive(Default)]
pub(super) struct ReplayTail {
    utf8: Utf8Tail,
    prefix: [u8; 32],
    len: usize,
    control: Control,
}

#[derive(Default, PartialEq)]
enum Control {
    #[default]
    Ground,
    Escape,
    Intermediate,
    Csi,
    BellTerminated,
    String,
}

impl ReplayTail {
    pub(super) fn observe(&mut self, bytes: &[u8], last_escape: Option<usize>) {
        use Control::*;
        self.utf8.observe(bytes);
        let suffix = if let Some(i) = last_escape {
            // The common case is a complete CSI followed by printable
            // output. A final byte anywhere in its body closes the CSI.
            if let [b'[', .., 0x40..=0x7e] = bytes[i + 1..] {
                self.control = Ground;
                return;
            }
            self.control = Escape;
            self.len = 1;
            self.prefix[0] = 0x1b;
            &bytes[i + 1..]
        } else if self.control == Ground {
            return;
        } else {
            bytes
        };
        for (i, &b) in suffix.iter().enumerate() {
            self.control = match (&self.control, b) {
                // A string can span megabytes of graphics data. No ESC
                // remains in the suffix, so only check for cancellation
                // or an accepted BEL terminator.
                (BellTerminated | String, _) => {
                    let end = if self.control == BellTerminated {
                        memchr::memchr3(0x07, 0x18, 0x1a, &suffix[i..])
                    } else {
                        memchr::memchr2(0x18, 0x1a, &suffix[i..])
                    };
                    if end.is_some() {
                        self.control = Ground;
                    }
                    return;
                }
                (_, 0x18 | 0x1a) => Ground,
                (_, 0..=0x1f | 0x7f) => continue,
                (Escape, b'[') => Csi,
                (Escape, b']') => BellTerminated,
                (Escape, b'_') if cfg!(feature = "terminal-core-images") => BellTerminated,
                (Escape, b'P' | b'X' | b'^' | b'_') => String,
                (Escape | Intermediate, 0x20..=0x2f) => Intermediate,
                (Csi, 0x20..=0x3f) => Csi,
                _ => Ground,
            };
            if self.control == Ground {
                break;
            }
            if let Some(slot) = self.prefix.get_mut(self.len) {
                *slot = b;
                self.len += 1;
            } else {
                self.len = self.prefix.len() + 1;
            }
        }
    }

    pub(super) fn pending(&self) -> bool {
        matches!(self.control, Control::BellTerminated | Control::String)
            || (self.control != Control::Ground && self.len > self.prefix.len())
    }

    pub(super) fn incomplete(&self) -> &[u8] {
        if self.control == Control::Ground {
            self.utf8.incomplete()
        } else if self.pending() {
            &[]
        } else {
            &self.prefix[..self.len]
        }
    }
}

/// The grid cannot represent an incomplete UTF-8 scalar. A resync at a
/// PTY read boundary must give the receiver its prefix before the next
/// read. Save only the last three bytes and validate them at export.
#[derive(Default)]
struct Utf8Tail([u8; 3]);

impl Utf8Tail {
    pub(super) fn observe(&mut self, bytes: &[u8]) {
        self.0 = match *bytes {
            [.., 0..=127] => [0; 3],
            [.., a, b, c] => [a, b, c],
            [b, c] => [self.0[2], b, c],
            [c] => [self.0[1], self.0[2], c],
            [] => return,
        };
    }

    pub(super) fn incomplete(&self) -> &[u8] {
        if let Some(i) = self.0.iter().rposition(|b| matches!(b, 0xc2..=0xf4))
            && let Err(err) = str::from_utf8(&self.0[i..])
            && err.valid_up_to() == 0
            && err.error_len().is_none()
        {
            return &self.0[i..];
        }
        &[]
    }
}

#[cfg(test)]
mod tests {

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_preserves_independent_indicators_and_history() {
        use super::super::{TerminalEngineKind, TerminalHistorySnapshot, TerminalScreen};

        for (cols, prefix) in [
            // Two wide indicators written out of order. Joining them would pull X up a row.
            (4, "\x1b[?2027h  🇦X\x1b[H🇧"),
            // Both the saved and live cursors hold a pending wrap at the second indicator.
            (4, "\x1b[?2027h  🇦\x1b7\r\x1b[31m🇧\x1b8"),
            // Independent indicators next to an intact flag, on a packed history row.
            (10, "\x1b[?2027he\u{301}    🇵🇱\x1b[4G🇧\x1b[2G🇦"),
        ] {
            let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 2, cols, 100);
            let mut original = new();
            original.process_bytes(prefix.as_bytes());
            for scroll in [false, true] {
                if scroll {
                    original.process_bytes(b"\r\n\r\n\r\n");
                    assert_eq!(original.total_scrollback_rows(), 2);
                }
                let mut full = new();
                full.process_bytes(&original.export_replay_bytes());
                let mut viewport = new();
                let mut bytes = Vec::new();
                assert!(original.write_viewport_replay_bytes(&mut bytes).unwrap());
                viewport.process_bytes(&bytes);
                if scroll {
                    bytes.clear();
                    assert!(original.write_history_snapshot(&mut bytes).unwrap());
                    let mut history = TerminalHistorySnapshot::decode(&bytes).unwrap();
                    assert_eq!(
                        viewport
                            .prepend_history_snapshot(&mut history, None)
                            .unwrap(),
                        2
                    );
                }
                for restored in [&mut full, &mut viewport] {
                    assert_eq!(
                        restored.total_scrollback_rows(),
                        original.total_scrollback_rows()
                    );
                    assert_eq!(restored.text_lines(0, 4), original.text_lines(0, 4));
                    if scroll {
                        restored.set_scrollback(2);
                        original.set_scrollback(2);
                    }
                    assert_eq!(restored.capture_frame(), original.capture_frame());
                    assert_eq!(
                        restored.render_snapshot().wrapped_rows,
                        original.render_snapshot().wrapped_rows
                    );
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_preserves_alternate_link_boundaries() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        for viewport in [false, true] {
            let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 12, 100);
            let mut source = new();
            source.process_bytes(b"\x1b]8;;https://example.test/\x07A\x1b[?1049h\x1b]8;;\x07X");
            let mut bytes = Vec::new();
            if viewport {
                assert!(source.write_viewport_replay_bytes(&mut bytes).unwrap());
            } else {
                source.write_replay_bytes(&mut bytes).unwrap();
            }
            let mut restored = new();
            restored.process_bytes(&bytes);
            assert!(restored.render_snapshot().hyperlinks.is_empty());
            restored.process_bytes(b"\x1b[?1049lB");
            source.process_bytes(b"\x1b[?1049lB");
            assert_eq!(
                restored.render_snapshot().hyperlinks,
                source.render_snapshot().hyperlinks
            );
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_preserves_link_on_replaced_wide_wrap_padding() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 3, 20);
        let mut source = new();
        source.process_bytes("\x1b]8;;https://example.test/\x07猫猫\x1b8\n中".as_bytes());
        let mut restored = new();
        restored.process_bytes(&source.export_replay_bytes());
        let before = source.render_snapshot();
        let after = restored.render_snapshot();
        assert_eq!(before.hyperlinks[0].end_col, 3);
        assert_eq!(after.hyperlinks, before.hyperlinks);
        assert_eq!(after.text, before.text);
        assert_eq!(after.wrapped_rows, before.wrapped_rows);
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_preserves_viewport_tab_stops() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 12, 100);
        let mut source = new();
        source.process_bytes(b"\x1b[3g\x1b[4G\x1bH\r");
        let mut bytes = Vec::new();
        assert!(source.write_viewport_replay_bytes(&mut bytes).unwrap());
        let mut restored = new();
        restored.process_bytes(&bytes);
        restored.process_bytes(b"\tX");
        assert_eq!(restored.render_snapshot().cursor_col, 4);
    }

    #[cfg(feature = "terminal-rust")]
    #[test]
    fn plain_history_replay_keeps_patches_tabs_and_link_boundaries() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let mut original = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 32, 100);
        // Replay initializes both screen buffers through mode 1049, which
        // saves the home cursor. Make that state explicit on both sides
        // before comparing the serialized bytes.
        original.process_bytes(b"\x1b7");
        for n in 0..50 {
            original.process_bytes(format!("log entry {n:03}\r\n").as_bytes());
        }
        // A shared base may start with a multibyte character, and the
        // edited column can replace a multibyte character with ASCII.
        let mut expected = String::new();
        for color in [31, 32] {
            for number in ["é", "1", "2", " ", "3"] {
                original
                    .process_bytes(format!("\x1b[{color}m✓ {number}\x1b[m done\r\n").as_bytes());
                expected.push_str(&format!("✓ {number} done\n"));
            }
        }
        // A shared wide base has different column and byte offsets.
        // Change both sides of a spacer and then switch bases.
        let wide = ["0東京a", "1東京b", "2京京é", "3東京d", "4上海e", "5上海f"];
        for line in wide {
            original.process_bytes(format!("{line}\r\n").as_bytes());
        }
        original.process_bytes(b"\x1b[8msecret\x1b[m\r\n\x1b[8msecRet\x1b[m\r\n");
        assert_eq!(
            original.export_text(50, 68),
            format!("{expected}{}\n      \n      ", wide.join("\n"))
        );
        // A unique ASCII line may have adjacent runs, an unstyled gap
        // and a final style that must end before the following row.
        let styled = original.total_text_lines() - 1;
        original.process_bytes(
            b"pre \x1b[31mred\x1b[34mblue\x1b[m gap \x1b[38;2;3;5;8mend\x1b[m\r\nplain\r\n",
        );
        // Byte offsets differ from columns on both sides of each
        // wide glyph. Change the color at the same run index too.
        original.process_bytes(
            "é\x1b[31m東🚀\x1b[34m🙂\x1b[m café\x1b[1m終\x1b[m\r\n\
             🐝\x1b[35m界\x1b[3mβ\x1b[m\r\n"
                .as_bytes(),
        );
        original
            .process_bytes(b"\x1b]8;;https://example.test/\x1b\\link\r\n\x1b]8;;\x1b\\plain\r\n");
        original.process_bytes(b"x\ty\r\n\r\n\x1b[34mblue\x1b[m\r\nend\r\n");
        original.process_bytes(
            "Zażółć\r\n東京 abc 漢字\r\n漢\t木\r\n\x1b[?2027h🇵🇱\r\n漢字\r\n🇺🇸\r\nend\r\n"
                .as_bytes(),
        );
        let bytes = original.export_replay_bytes();
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 32, 100);
        restored.process_bytes(&bytes);
        assert_eq!(
            restored.text_lines(0, restored.total_text_lines()),
            original.text_lines(0, original.total_text_lines())
        );
        assert_eq!(restored.export_replay_bytes(), bytes);
        for first in [styled, styled + 2] {
            let offset = original.total_scrollback_rows() - first;
            original.set_scrollback(offset);
            restored.set_scrollback(offset);
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines
            );
        }
    }

    #[test]
    fn replay_resumes_dec_line_drawing_on_active_and_saved_cursors() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let engines = [
            #[cfg(feature = "terminal")]
            TerminalEngineKind::Alacritty,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native,
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty,
        ];
        for source in engines {
            for (prefix, suffix, expected) in [
                ("MARK\x1b(0lq", "qk\x1b(B!", "MARK┌──┐!"),
                ("\x1b)0\x0elq", "qk\x0fq", "┌──┐q"),
                ("\x1b)0l", "\x0eqk", "l─┐"),
                ("\x1b(0l\x1b7\x1b(Bxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b)0\x0el\x1b7\x1b)Bxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b)0\x0el\x1b7\x0fxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b(0l\x1b[?1049h\x1b[H\x1b(Bq\x1b)0\x0el", "qk", "q┌─┐"),
                ("\x1b[?1049h\x1b(0l\x1b7\x1b(Bxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b(0l\x1b[?1049h\x1b(Bxyz", "\x1b[?1049lqk", "┌─┐"),
                ("\x1b)0\x0el\x1b[?1049h\x0fxyz", "\x1b[?1049lqk", "┌─┐"),
                ("\x1b(0l\x1b7\x1b(Bxyz\x1b8", "qk", "┌─┐z"),
                ("\x1b(0l\x1b7\x1bcq", "\x1b8k", "k"),
                ("\x1b(0l\x1b7\x1b(Bq\x1b7xy", "\x1b8k", "┌qky"),
            ] {
                let mut live = TerminalScreen::with_engine(source, 4, 20, 10);
                live.process_bytes(prefix.as_bytes());
                let replay = live.export_replay_bytes();
                live.process_bytes(suffix.as_bytes());
                assert_eq!(
                    live.text_lines(0, 1),
                    [expected],
                    "live {source:?} {prefix:?}"
                );
                for receiver in engines {
                    let mut restored = TerminalScreen::with_engine(receiver, 4, 20, 10);
                    for byte in &replay {
                        restored.process_bytes(std::slice::from_ref(byte));
                    }
                    restored.process_bytes(suffix.as_bytes());
                    assert_eq!(
                        restored.text_lines(0, 1),
                        [expected],
                        "{source:?} -> {receiver:?} {prefix:?}"
                    );
                }
            }
            // The first graphic after a filled margin must still wrap.
            let mut live = TerminalScreen::with_engine(source, 3, 2, 10);
            live.process_bytes(b"\x1b(0lq");
            let replay = live.export_replay_bytes();
            for receiver in engines {
                let mut restored = TerminalScreen::with_engine(receiver, 3, 2, 10);
                restored.process_bytes(&replay);
                restored.process_bytes(b"qk");
                assert_eq!(
                    restored.text_lines(0, 2),
                    ["┌─", "─┐"],
                    "{source:?} -> {receiver:?}"
                );
            }
        }
    }

    #[cfg(any(
        feature = "terminal-rust",
        not(feature = "terminal"),
        feature = "terminal-ghostty"
    ))]
    #[test]
    fn replay_keeps_primary_saved_graphics_when_mode_47_copies_the_cursor() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // These engines implement the screen switches that leave DECSC intact.
        for kind in [
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native,
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty,
        ] {
            let new = || TerminalScreen::with_engine(kind, 4, 20, 10);
            for mode in [47, 1047] {
                let mut live = new();
                live.process_bytes(
                    format!("\x1b)0\x0el\x1b7\x0fxyz\x1b[?{mode}h\x1b[Halt").as_bytes(),
                );
                let mut restored = new();
                let mut replay = Vec::new();
                assert!(live.write_viewport_replay_bytes(&mut replay).unwrap());
                restored.process_bytes(&replay);
                for screen in [&mut live, &mut restored] {
                    screen.process_bytes(format!("\x1b[?{mode}l\x1b8qk").as_bytes());
                    assert_eq!(screen.text_lines(0, 1), ["┌─┐z"], "{kind:?} {mode}");
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_keeps_tab_revealed_by_overwriting_wrapped_wide_glyph() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // Seed 58815. HT annotates the last-column wrap padding. Its marker
        // becomes visible only after a narrow write replaces the wide glyph.
        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 9, 20);
        for erase in ["", "\x1b[K"] {
            let mut live = new();
            live.process_bytes("\t\x1b[44m中\x1b[m\x1b[?6l\t\t\x1b[2;1H".as_bytes());
            live.process_bytes(erase.as_bytes());
            let mut restored = new();
            restored.process_bytes(&live.export_replay_bytes());
            for screen in [&mut live, &mut restored] {
                let glyph = if erase.is_empty() { "中" } else { "" };
                assert_eq!(
                    screen.export_text(0, usize::MAX),
                    format!("\t       \n{glyph}\n\n")
                );
                screen.process_bytes(b"!");
                assert_eq!(screen.export_text(0, usize::MAX), "\t       \t\n!\n\n");
            }
            assert_eq!(
                live.render_snapshot().color_lines,
                restored.render_snapshot().color_lines
            );
        }
    }

    #[test]
    fn replay_keeps_tabs_reflowed_to_the_wrapped_margin() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // Ghostty stores spaces rather than HT markers.
        for kind in [
            #[cfg(feature = "terminal")]
            TerminalEngineKind::Alacritty,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native,
        ] {
            // A tab originally points at a stop further right. Narrowing moves
            // the marker to the final column, sometimes in the history ring.
            for (start, input, rows, cols) in [
                (5, "\x1b[2;3H\t", 2, 3),
                (9, "ABC\t", 1, 4),
                (6, "\t", 1, 1),
                (6, "\x1b[44m\x1b[K\t\x1b[m", 5, 1),
            ] {
                let new = |rows, cols| TerminalScreen::with_engine(kind, rows, cols, 20);
                let mut original = new(4, start);
                original.process_bytes(input.as_bytes());
                original.resize(rows, cols);
                let text = |s: &TerminalScreen| s.text_lines(0, s.total_text_lines());
                let expected = text(&original);
                assert!(
                    expected.iter().any(|line| line.ends_with('\t')),
                    "{input:?}: {expected:?}"
                );
                let mut restored = new(rows, cols);
                for byte in original.export_replay_bytes() {
                    restored.process_bytes(&[byte]);
                }
                assert_eq!(text(&restored), expected, "{input:?}");
                let before = original.render_snapshot();
                let after = restored.render_snapshot();
                assert_eq!(after.wrapped_rows, before.wrapped_rows, "{input:?}");
                assert_eq!(after.color_lines, before.color_lines, "{input:?}");
                assert_eq!(
                    (after.cursor_row, after.cursor_col),
                    (before.cursor_row, before.cursor_col)
                );
                // A later DECRC must not revive the temporary pending wrap.
                restored.process_bytes(b"\x1b8Z");
                assert_eq!(restored.capture_frame().cell(0, 0).symbol, "Z");
            }
        }
    }

    #[cfg(all(feature = "terminal-ghostty", feature = "terminal-native"))]
    #[test]
    fn ghostty_replay_into_native_keeps_alternate_blanks_at_default_background() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let mut source = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, 2, 6, 8);
        source.process_bytes(b"main\x1b[44m\x1b[?1049h\x1b[0m\x1b[2J\x1b[Halt");
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 6, 8);
        restored.process_bytes(&source.export_replay_bytes());
        assert_eq!(restored.capture_frame().cells, source.capture_frame().cells);

        for screen in [&mut source, &mut restored] {
            screen.process_bytes(b"\x1b[?1049lX");
        }
        assert_eq!(restored.capture_frame().cells, source.capture_frame().cells);
        assert_eq!(restored.total_scrollback_rows(), 0);
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_preserves_default_blanks_after_colored_alternate_entry() {
        use super::super::{TerminalEngineKind, TerminalScreen};
        for mode in [47, 1049] {
            let new =
                |rows, cols| TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 8);
            let mut original = new(2, 4);
            original.process_bytes(format!("main\x1b[44m\x1b[?{mode}h").as_bytes());
            original.resize(3, 6);
            let mut restored = new(3, 6);
            restored.process_bytes(&original.export_replay_bytes());
            assert_eq!(
                restored.text_lines(0, 3),
                original.text_lines(0, 3),
                "mode {mode}"
            );
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines
            );
            for screen in [&mut original, &mut restored] {
                screen.process_bytes(format!("\x1b[?{mode}l\x1b[HX").as_bytes());
            }
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines
            );
            assert_eq!(
                restored.total_scrollback_rows(),
                original.total_scrollback_rows()
            );
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_keeps_cluster_mode_across_independent_glyphs() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 40, 4);
        let mut original = new();
        original.process_bytes("\x1b[?2027h👩🏿‍🦯 😀 👨🏽‍🍳".as_bytes());
        let bytes = original.export_replay_bytes();
        assert!(!bytes.windows(8).any(|s| s == b"\x1b[?2027l"));

        // A wide cell's spacer must not stand in for its base. Otherwise
        // the trailing ZWJ joins the next emoji across a scalar-mode edit.
        original.process_bytes(" 👩🏿‍\x1b[?2027l😀".as_bytes());
        let mut restored = new();
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            screen.process_bytes("!🇯🇵".as_bytes());
        }
        let before = original.render_snapshot();
        let after = restored.render_snapshot();
        assert_eq!(before.color_lines, after.color_lines);
        assert_eq!(before.cursor_col, after.cursor_col);

        // A shorter screen archives the first three rows. Compare the
        // actual wire through the final marker with the same cells live.
        let repaint = |height| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, height, 40, 8);
            s.process_bytes(
                concat!(
                    "\x1b[?2027h👩🏿‍🦯 😀 👨🏽‍🍳\r\n",
                    "🇵🇱文e\u{301}👩🏽‍🚀\r\n",
                    "🧑‍🚀 👩🏿‍\x1b[?2027l😀\r\n",
                    "END"
                )
                .as_bytes(),
            );
            let mut bytes = s.export_replay_bytes();
            bytes.truncate(bytes.windows(3).position(|w| w == b"END").unwrap());
            bytes
        };
        assert_eq!(repaint(1), repaint(4));
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn regional_indicators_join_after_growing_a_nonwrapping_alternate_screen() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = |cols| TerminalScreen::with_engine(TerminalEngineKind::Native, 1, cols, 20);
        let mut original = new(2);
        original.process_bytes(b"\x1b[?1049h\x1b[?7lab\x1b[?2027h");
        original.resize(1, 5);
        original.process_bytes("🇯🇵".as_bytes());
        let mut restored = new(5);
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            assert_eq!(screen.text_lines(0, 1), ["a🇯🇵"]);
            screen.process_bytes(b"!");
            assert_eq!(screen.text_lines(0, 1), ["a🇯🇵!"]);
            assert_eq!(screen.render_snapshot().cursor_col, 4);
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_keeps_separate_clusters_across_a_soft_wrap() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new =
            |rows, cols| TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
        let mut original = new(4, 8);
        original.process_bytes("\x1b[?2027h👩\u{200d}ab\x1b[1G".as_bytes());
        original.resize(1, 2);
        original.process_bytes("❤️".as_bytes());
        let mut restored = new(1, 2);
        restored.process_bytes(&original.export_replay_bytes());
        assert_eq!(restored.text_lines(0, 2), ["👩\u{200d}", "❤️"]);
        assert_eq!(original.text_lines(0, 2), restored.text_lines(0, 2));
        assert_eq!(
            original.render_snapshot().color_lines,
            restored.render_snapshot().color_lines
        );

        // Widening now places both clusters on the same line. A second
        // replay must preserve the break even without a physical wrap.
        original.resize(5, 6);
        original.process_bytes(b"01234");
        let mut wider = new(5, 6);
        wider.process_bytes(&original.export_replay_bytes());
        assert_eq!(original.text_lines(0, 5), wider.text_lines(0, 5));
        assert_eq!(
            original.render_snapshot().color_lines,
            wider.render_snapshot().color_lines
        );
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_preserves_a_bottom_row_wrapped_below_the_scroll_region() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 3, 5);
        let mut original = new();
        original.process_bytes(b"\x1b[2;3r\x1b[4;1Habc ");
        let mut restored = new();
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            assert!(screen.render_snapshot().wrapped_rows[3]);
            screen.process_bytes(b"X");
            assert_eq!(screen.text_lines(3, 4), [" Xc"]);
        }

        // Two consecutive soft wraps, the second below the margins.
        for (prefix, last) in [("abcde", "fg"), ("ab中d", "fg"), ("ab中d", "f界")] {
            let mut s = new();
            s.process_bytes(format!("\x1b[3;1H{prefix}\x1b[2;3r\x1b[4;3H{last}").as_bytes());
            let mut replay = new();
            replay.process_bytes(&s.export_replay_bytes());
            assert_eq!(&s.render_snapshot().wrapped_rows[2..], &[true, true]);
            assert_eq!(s.capture_frame(), replay.capture_frame());
            s.resize(4, 6);
            replay.resize(4, 6);
            assert_eq!(s.text_lines(0, 4), replay.text_lines(0, 4));
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_keeps_the_next_print_in_its_original_cell() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 4, 20);
        for (setup, next) in [
            ("abcd", "!"),
            ("ab中", "!"),
            ("\x1b[44mabcé\u{301}\x1b[31m", "!"),
            ("\x1b[?2027hab🇵🇱", "!"),
            ("abcd\x1b[Z", "!"),
            ("abcd\x1b[1K", "!"),
            ("\x1b[2;3r\x1b[3;1Habcd", "!"),
            ("\x1b[2;3r\x1b[?6h\x1b[2;1Habcd", "!"),
            ("abc\r\x1b[4h", "!"),
            ("\x1b[31mabc\x1b7\x1b[0m\x1b[3;2H", "\x1b8!"),
            ("ab中\x1b7\x1b[3;2H", "\x1b8!"),
            ("abcd\x1b[?1049h\x1b[H0123", "\x1b[?1049l!"),
            ("abcd\x1b[?1049h\x1b[H0123", "!"),
            (
                "\x1b[2;3H\x1b[1m\x1b7\x1b[0m\x1b[4;2H\x1b[?47hx",
                "\x1b[?47l\x1b8!",
            ),
            ("\x1b[2;3H\x1b7\x1b[4;2H\x1b[?47hx", "\x1b[?1049l!"),
        ] {
            let mut original = new();
            original.process_bytes(setup.as_bytes());
            let mut restored = new();
            for byte in original.export_replay_bytes() {
                restored.process_bytes(&[byte]);
            }
            for input in ["", next] {
                for screen in [&mut original, &mut restored] {
                    screen.process_bytes(input.as_bytes());
                }
                let before = original.render_snapshot();
                let after = restored.render_snapshot();
                assert_eq!(after.color_lines, before.color_lines, "{setup:?} {input:?}");
                assert_eq!(
                    after.wrapped_rows, before.wrapped_rows,
                    "{setup:?} {input:?}"
                );
                assert_eq!(
                    (after.cursor_row, after.cursor_col),
                    (before.cursor_row, before.cursor_col),
                    "{setup:?} {input:?}"
                );
                assert_eq!(
                    restored.text_lines(0, restored.total_text_lines()),
                    original.text_lines(0, original.total_text_lines()),
                    "{setup:?} {input:?}"
                );
            }
        }
    }

    /// Receivers without modes 47 and 1047 must still switch screens, so
    /// the alternate repaint never lands on the primary screen.
    #[cfg(feature = "terminal-native")]
    #[test]
    fn native_alternate_replay_keeps_the_primary_screen_on_every_receiver() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let receivers = [
            TerminalEngineKind::Native,
            TerminalEngineKind::Alacritty,
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty,
        ];
        for (enter, exit) in [("47", "1049"), ("1047", "1049"), ("1049", "1049")] {
            let mut source = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 10);
            source.process_bytes(format!("primary\x1b[?{enter}h\x1b[2;3Halt").as_bytes());
            let replay = source.export_replay_bytes();
            for kind in receivers {
                let mut restored = TerminalScreen::with_engine(kind, 4, 12, 10);
                restored.process_bytes(&replay);
                assert_eq!(
                    restored.text_lines(0, 4),
                    ["", "  alt", "", ""],
                    "{kind:?} {enter}"
                );
                restored.process_bytes(format!("\x1b[?{exit}l").as_bytes());
                assert_eq!(restored.text_lines(0, 1), ["primary"], "{kind:?} {enter}");
            }
        }
        // Mode 47 keeps the primary saved cursor for a later DECRC.
        let mut original = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 10);
        original.process_bytes(b"\x1b[2;3H\x1b7\x1b[4;1H\x1b[?47hx");
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 10);
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            screen.process_bytes(b"\x1b[?47l\x1b8!");
        }
        let (before, after) = (original.render_snapshot(), restored.render_snapshot());
        assert_eq!(
            (after.cursor_row, after.cursor_col),
            (before.cursor_row, before.cursor_col)
        );
        assert_eq!(restored.text_lines(0, 4), original.text_lines(0, 4));
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_restores_a_saved_pending_advance_without_detaching_the_wrap() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 4, 10);
        let mut original = new();
        original.process_bytes(b"abcd\x1b7ef");
        let mut restored = new();
        restored.process_bytes(&original.export_replay_bytes());
        assert!(restored.render_snapshot().wrapped_rows[0]);
        let mut widened = new();
        widened.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut widened] {
            screen.resize(3, 8);
        }
        assert_eq!(widened.text_lines(0, 3), ["abcdef", "", ""]);
        assert_eq!(widened.text_lines(0, 3), original.text_lines(0, 3));
        // The saved advance still wraps the next print after DECRC.
        restored.process_bytes(b"\x1b8X");
        assert_eq!(restored.text_lines(0, 2), ["abcd", "Xf"]);
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_keeps_the_saved_cursor_across_later_resizes() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        for (setup, next) in [
            ("\x1b[2;15H\x1b7\x1b[H", "\x1b8!"),
            ("\x1b[2;1Habcdefghijklmn\x1b[?1049h", "\x1b[?1049l\x1b8!"),
        ] {
            let mut original = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 20, 20);
            original.process_bytes(setup.as_bytes());
            original.resize(4, 10);
            let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 10, 20);
            restored.process_bytes(&original.export_replay_bytes());
            for screen in [&mut original, &mut restored] {
                screen.resize(4, 20);
                screen.process_bytes(next.as_bytes());
            }
            let (before, after) = (original.render_snapshot(), restored.render_snapshot());
            assert_eq!(
                (after.cursor_row, after.cursor_col),
                (before.cursor_row, before.cursor_col),
                "{setup:?}"
            );
            assert_eq!(
                restored.text_lines(0, restored.total_text_lines()),
                original.text_lines(0, original.total_text_lines()),
                "{setup:?}"
            );
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_keeps_custom_backtab_and_one_row_width_clusters() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let cases: &[((u16, u16), &str, &[&str])] = &[
            // Custom backtab targets (live, cleared defaults, DECSC, hidden primary, cleared stop).
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z", &["!", "\r\t!"]),
            (
                (2, 10),
                "\x1b[3g\x1b[4G\x1bH\x1b[1G0123456789\x1b[Z",
                &["!", "\r\t!", "\x1b[Z!"],
            ),
            (
                (2, 12),
                "\x1b[3g\x1b[5G\x1bH\x1b[9G\x1bH\x1b[1G0123456789ab\x1b[Z",
                &["\x1b[Z\x1b[D!"],
            ),
            (
                (2, 4),
                "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b7\x1b[2;1H",
                &["\x1b8!"],
            ),
            (
                (2, 4),
                "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b[0g",
                &["!", "\r\t!"],
            ),
            (
                (2, 4),
                "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b[?1049h",
                &["\x1b[?1049l!"],
            ),
            // One-row grids ending in width-changing or wide grapheme clusters.
            ((1, 4), "\x1b[?2027hab🇵🇱", &["!"]),
            ((1, 4), "\x1b[?2027hab❤\u{fe0f}", &["!"]),
            ((1, 4), "\x1b[?2027hab👍🏽", &["!"]),
            ((1, 4), "\x1b[?2027hab👨‍👩‍👧", &["!"]),
            ((1, 4), "\x1b[?2027habc\x1b[?7l⌚\u{fe0e}\x1b[?7h", &["!"]),
            ((1, 1), "\x1b[?2027h⚡\u{fe0e}", &["!"]),
            // Combined one-row wide cluster + custom backtab / DECSC / DECOM.
            (
                (1, 4),
                "\x1b[?2027h\x1b[2G\x1bH\x1b[1Gab🇵🇱\x1b[Z",
                &["!", "\r\t!"],
            ),
            ((1, 4), "\x1b[?2027hab🇵🇱\x1b7\x1b[1;1Hx", &["\x1b8!"]),
            ((1, 4), "\x1b[?2027hx\x1b7y🇵🇱", &["!", "\x1b8!"]),
            ((1, 4), "\x1b[?6h\x1b[?2027hab🇵🇱", &["!"]),
            // Multi-row grid where every row ends in a width-changing cluster.
            ((2, 4), "\x1b[?2027hab🇵🇱\r\ncd👍🏽", &["!"]),
        ];

        for &((rows, cols), setup, futures) in cases {
            for &next in futures {
                let mut original =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
                original.process_bytes(setup.as_bytes());
                let mut restored =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
                for byte in original.export_replay_bytes() {
                    restored.process_bytes(&[byte]);
                }
                for input in ["", next] {
                    for screen in [&mut original, &mut restored] {
                        screen.process_bytes(input.as_bytes());
                    }
                    let before = original.render_snapshot();
                    let after = restored.render_snapshot();
                    assert_eq!(after.color_lines, before.color_lines, "{setup:?} {input:?}");
                    assert_eq!(
                        after.wrapped_rows, before.wrapped_rows,
                        "{setup:?} {input:?}"
                    );
                    assert_eq!(
                        (after.cursor_row, after.cursor_col),
                        (before.cursor_row, before.cursor_col),
                        "{setup:?} {input:?}"
                    );
                    assert_eq!(
                        restored.text_lines(0, restored.total_text_lines()),
                        original.text_lines(0, original.total_text_lines()),
                        "{setup:?} {input:?}"
                    );
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_custom_tabs_and_clusters_interoperate_across_engines() {
        use super::super::engine::ENGINES;
        use super::super::{TerminalEngineKind, TerminalScreen};

        for &((rows, cols), setup, next) in &[
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z", "!"),
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z", "\r\t!"),
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b[0g", "!"),
            ((1, 4), "\x1b[?2027hab🇵🇱", "!"),
            ((1, 4), "\x1b[?2027hab❤\u{fe0f}", "!"),
        ] {
            let mut native =
                TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
            native.process_bytes(setup.as_bytes());
            let replay = native.export_replay_bytes();

            for &kind in ENGINES {
                let mut direct = TerminalScreen::with_engine(kind, rows, cols, 20);
                direct.process_bytes(setup.as_bytes());
                let mut from_replay = TerminalScreen::with_engine(kind, rows, cols, 20);
                from_replay.process_bytes(&replay);

                for input in ["", next] {
                    for screen in [&mut direct, &mut from_replay] {
                        screen.process_bytes(input.as_bytes());
                    }
                    let expected = direct.render_snapshot();
                    let actual = from_replay.render_snapshot();
                    assert_eq!(actual.text, expected.text, "{kind:?} {setup:?} {input:?}");
                    assert_eq!(
                        (actual.cursor_row, actual.cursor_col),
                        (expected.cursor_row, expected.cursor_col),
                        "{kind:?} {setup:?} {input:?}"
                    );
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_restores_pending_advance_without_overwriting_tabs_or_padding() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // 1-row grid ending in HT with pending advance restored via DECRC.
        let mut ht = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 4, 8);
        ht.process_bytes(b"abc \x1b7\x1b[C\t\x1b8");
        let mut ht_restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 4, 8);
        ht_restored.process_bytes(&ht.export_replay_bytes());
        assert_eq!(ht_restored.text_lines(0, 1), ht.text_lines(0, 1));
        assert_eq!(
            ht_restored.render_snapshot().color_lines,
            ht.render_snapshot().color_lines
        );

        for s in [&mut ht, &mut ht_restored] {
            s.process_bytes(b"X");
            assert_eq!(s.text_lines(0, 2), ["abc\t", "X"]);
        }

        // 2-col 1-row grid starting with a widened narrow base after a leading wide spacer.
        let mut spacer = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 2, 8);
        spacer.process_bytes("\x1b[?2027ha❤\u{fe0f}".as_bytes());
        let mut spacer_restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 2, 8);
        spacer_restored.process_bytes(&spacer.export_replay_bytes());
        assert_eq!(
            spacer_restored.text_lines(0, spacer_restored.total_text_lines()),
            spacer.text_lines(0, spacer.total_text_lines())
        );
        for s in [&mut spacer, &mut spacer_restored] {
            s.process_bytes(b"X");
            assert_eq!(s.text_lines(0, 3), ["a", "❤\u{fe0f}", "X"]);
        }
        spacer.resize(1, 4);
        spacer_restored.resize(1, 4);
        assert_eq!(
            spacer_restored.text_lines(0, spacer_restored.total_text_lines()),
            spacer.text_lines(0, spacer.total_text_lines())
        );
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn cursor_report_restore_requires_a_complete_supported_record() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 4, 8);
        let valid = b"\x1bP1$t1;4;1;@;@;I;0;2;@;BBBB\x1b\\";
        for cut in 0..=valid.len() {
            let mut s = new();
            s.process_bytes(b"\x1b[2;4r");
            s.process_bytes(&valid[..cut]);
            s.process_bytes(&valid[cut..]);
            s.process_bytes(b"X");
            assert_eq!(s.text_lines(0, 4), ["", "    ", "X", ""]);
            assert!(s.drain_responses().is_empty());
        }
        for bad in [
            "1$t1;4;1;@;@;H;0;2;@;BBBB\x18",
            "1$t2;4;1;@;@;H;0;2;@;BBBB\x1a",
            "1;2$t1;4;1;@;@;H;0;2;@;BBBB",
            "1$t1;4;1;@;@;Z;0;2;@;BBBB",
            "1$t+1;4;1;@;@;H;0;2;@;BBBB",
            "1$t1;0;1;@;@;H;0;2;@;BBBB",
            "1$t00000000000001;4;1;@;@;H;0;2;@;BBBB",
        ] {
            let mut s = new();
            s.process_bytes(format!("a\x1bP{bad}\x1b\\X").as_bytes());
            assert_eq!(s.text_lines(0, 1), ["aX"], "{bad:?}");
        }
    }

    #[test]
    fn replay_carries_a_split_utf8_character_into_the_next_read() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            for glyph in ["ł", "中", "🦀"] {
                for split in 1..glyph.len() {
                    let mut source = TerminalScreen::with_engine(kind, 3, 16, 8);
                    source.process_bytes(b"job ");
                    for byte in glyph.as_bytes()[..split].chunks(1) {
                        source.process_bytes(byte);
                    }
                    let mut replay = Vec::new();
                    assert!(source.write_viewport_replay_bytes(&mut replay).unwrap());
                    assert_eq!(source.export_replay_bytes(), replay);
                    let rest = [&glyph.as_bytes()[split..], " é".as_bytes()].concat();
                    for &target in ENGINES {
                        let mut copy = TerminalScreen::with_engine(target, 3, 16, 8);
                        copy.process_bytes(&replay);
                        copy.process_bytes(&rest);
                        assert_eq!(
                            copy.export_text(0, 3).trim_end(),
                            format!("job {glyph} é"),
                            "{kind:?} to {target:?} at {split}"
                        );
                    }
                    source.reset();
                    assert!(
                        !source
                            .export_replay_bytes()
                            .ends_with(&glyph.as_bytes()[..split])
                    );
                }
            }
        }
    }

    #[test]
    fn replay_resumes_split_controls_without_repeating_events() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            let input = b"M\x1b[2;3H\x1b(0lqk";
            for cut in 1..input.len() {
                let mut source = TerminalScreen::with_engine(kind, 3, 10, 8);
                for byte in input[..cut].chunks(1) {
                    source.process_bytes(byte);
                }
                assert!(!source.replay_pending());
                let replay = source.export_replay_bytes();
                for &receiver in ENGINES {
                    let mut copy = TerminalScreen::with_engine(receiver, 3, 10, 8);
                    copy.process_bytes(&replay);
                    copy.process_bytes(&input[cut..]);
                    assert_eq!(
                        copy.text_lines(0, 2),
                        ["M", "  ┌─┐"],
                        "{kind:?} to {receiver:?} at {cut}"
                    );
                }
            }

            let mut source = TerminalScreen::with_engine(kind, 3, 10, 8);
            source.process_bytes(b"\x1b[1\x07;");
            assert!(source.export_replay_bytes().ends_with(b"\x1b[1;"));
            source.process_bytes(&[b'2'; 40]);
            assert!(source.replay_pending());
            source.process_bytes(b"m");
            assert!(!source.replay_pending());
            for prefix in [b"\x1b]52;c;".as_slice(), b"\x1bPq", b"\x1b_"] {
                source.process_bytes(prefix);
                source.process_bytes(b"hidden");
                assert!(source.replay_pending());
                assert!(
                    !source
                        .export_replay_bytes()
                        .windows(6)
                        .any(|s| s == b"hidden")
                );
                source.process_bytes(b"\x1b\\");
                assert!(!source.replay_pending());
            }
        }
    }

    #[test]
    fn timed_out_synchronized_update_can_seed_a_client_mid_sequence() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            let mut source = TerminalScreen::with_engine(kind, 3, 12, 8);
            source.process_bytes(b"\x1b[?2026hHELLO\x1b[2;");
            assert!(source.replay_pending());
            source.commit_synchronized_update();
            assert!(!source.replay_pending(), "{kind:?}");
            let replay = source.export_replay_bytes();
            assert_eq!(source.commit_synchronized_update(), Default::default());
            for &receiver in ENGINES {
                let mut copy = TerminalScreen::with_engine(receiver, 3, 12, 8);
                copy.process_bytes(&replay);
                copy.process_bytes(b"3Hworld\x1b[?2026l!");
                assert_eq!(
                    copy.text_lines(0, 2),
                    ["HELLO", "  world!"],
                    "{kind:?} to {receiver:?}"
                );
            }
            source.process_bytes(b"3Hworld\x1b[?2026l!");
            assert_eq!(source.text_lines(0, 2), ["HELLO", "  world!"]);
        }
    }

    #[test]
    fn replay_after_synchronized_update_preserves_editing_modes() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            let mut source = TerminalScreen::with_engine(kind, 3, 10, 8);
            source.process_bytes(b"\x1b[?2026habcd\r");
            assert!(source.synchronized_update_pending(), "{kind:?}");
            source.process_bytes(b"\x1b[4h\x1b[20h\x1b[?2026l");
            assert!(!source.synchronized_update_pending(), "{kind:?}");
            let replay = source.export_replay_bytes();
            for &target in ENGINES {
                let mut copy = TerminalScreen::with_engine(target, 3, 10, 8);
                copy.process_bytes(&replay);
                copy.process_bytes(b"x\nY");
                // Compare LF with the receiver's own live semantics.
                // Some engines report LNM but only apply it to NEL.
                let mut live = TerminalScreen::with_engine(target, 3, 10, 8);
                live.process_bytes(b"abcd\r\x1b[4h\x1b[20hx\nY");
                let text = copy.export_text(0, 3);
                assert!(
                    text.starts_with("xabcd\n"),
                    "{kind:?} to {target:?}: {text:?}"
                );
                assert_eq!(text, live.export_text(0, 3), "{kind:?} to {target:?}");
            }
        }
    }

    #[test]
    fn replay_preserves_styled_trailing_blanks_across_engines() {
        use super::super::TerminalScreen;
        use super::super::engine::ENGINES;

        let cases: &[(&str, &[u8])] = &[
            ("bold", b"ok\x1b[1m \x1b[0m   \r\n"),
            ("dim", b"ok\x1b[2m \x1b[0m   \r\n"),
            ("italic", b"ok\x1b[3m \x1b[0m   \r\n"),
            ("hidden", b"ok\x1b[8m \x1b[0m   \r\n"),
            ("underline_color", b"ok\x1b[58;2;255;0;0m \x1b[0m   \r\n"),
            ("last_col_bold", b"1234567\x1b[1m \x1b[0m\r\nnext"),
            ("wrapped_then_bold", b"12345678\x1b[1m \x1b[0m   \r\n"),
            (
                "linked_bold_space",
                b"ok\x1b]8;;https://example.test/\x1b\\\x1b[1m \x1b[0m\x1b]8;;\x1b\\  \r\n",
            ),
            (
                "alt_screen_bold",
                b"main\x1b[1m \x1b[0m\x1b[?1049halt\x1b[1m \x1b[0m   \r\n",
            ),
            (
                "history_and_live",
                b"h0\x1b[1m \x1b[0m  \r\nh1\x1b[3m \x1b[0m  \r\nplain\r\nv0\x1b[2m \x1b[0m  \r\nv1\x1b[8m \x1b[0m",
            ),
        ];

        for &kind in ENGINES {
            for &(name, input) in cases {
                let mut original = TerminalScreen::with_engine(kind, 3, 8, 16);
                original.process_bytes(input);
                let bytes = original.export_replay_bytes();
                let mut restored = TerminalScreen::with_engine(kind, 3, 8, 16);
                restored.process_bytes(&bytes);

                let before = original.render_snapshot();
                let after = restored.render_snapshot();
                assert_eq!(after.text, before.text, "{kind:?} {name}");
                assert_eq!(after.color_lines, before.color_lines, "{kind:?} {name}");
                assert_eq!(after.underlines, before.underlines, "{kind:?} {name}");
                assert_eq!(after.hyperlinks, before.hyperlinks, "{kind:?} {name}");
                assert_eq!(after.wrapped_rows, before.wrapped_rows, "{kind:?} {name}");
                assert_eq!(
                    (after.cursor_row, after.cursor_col),
                    (before.cursor_row, before.cursor_col),
                    "{kind:?} {name}"
                );
                let frame = restored.capture_frame();
                assert_eq!(frame, original.capture_frame(), "{kind:?} {name}");
                match name {
                    "bold" => {
                        assert!(frame.cell(2, 0).modifiers.bold, "{kind:?} bold cell");
                        assert!(!frame.cell(3, 0).modifiers.bold, "{kind:?} plain tail");
                    }
                    "dim" => assert!(frame.cell(2, 0).modifiers.dim, "{kind:?} dim cell"),
                    "italic" => assert!(frame.cell(2, 0).modifiers.italic, "{kind:?} italic cell"),
                    "hidden" => assert!(frame.cell(2, 0).modifiers.hidden, "{kind:?} hidden cell"),
                    "underline_color" => assert_eq!(
                        frame.cell(2, 0).underline_color,
                        crate::style::Color::Rgb(255, 0, 0),
                        "{kind:?} underline_color cell"
                    ),
                    _ => {}
                }
                assert_eq!(
                    restored.text_lines(0, restored.total_text_lines()),
                    original.text_lines(0, original.total_text_lines()),
                    "{kind:?} {name}"
                );

                let history = original.total_scrollback_rows();
                assert_eq!(
                    restored.total_scrollback_rows(),
                    history,
                    "{kind:?} {name} history"
                );
                if history > 0 {
                    original.set_scrollback(history);
                    restored.set_scrollback(history);
                    assert_eq!(
                        restored.render_snapshot().color_lines,
                        original.render_snapshot().color_lines,
                        "{kind:?} {name} scrollback colors"
                    );
                    assert_eq!(
                        restored.capture_frame(),
                        original.capture_frame(),
                        "{kind:?} {name} scrollback frame"
                    );
                }
                if name == "alt_screen_bold" {
                    for screen in [&mut original, &mut restored] {
                        screen.process_bytes(b"\x1b[?1049l");
                    }
                    let primary = restored.capture_frame();
                    assert_eq!(
                        primary,
                        original.capture_frame(),
                        "{kind:?} {name} primary frame"
                    );
                    assert!(
                        primary.cell(4, 0).modifiers.bold,
                        "{kind:?} primary bold cell"
                    );
                }
            }

            // Keep the following graphic identical so the REP register also matches.
            // Plain trailing blanks on the first row must still be trimmed.
            let mut trimmed = TerminalScreen::with_engine(kind, 3, 8, 16);
            trimmed.process_bytes(b"ok\r\n!");
            let mut spaced = TerminalScreen::with_engine(kind, 3, 8, 16);
            spaced.process_bytes(b"ok   \r\n!");
            assert_eq!(
                spaced.export_replay_bytes(),
                trimmed.export_replay_bytes(),
                "{kind:?} plain trailing spaces"
            );
        }
    }
}
