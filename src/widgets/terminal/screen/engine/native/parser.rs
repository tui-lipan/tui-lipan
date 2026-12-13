//! Bound vte's growable OSC buffer even when a child never ends the string.
//! Leave decoding to vte. Only split at an OSC opener, a terminator or the limit.
use super::{Dispatch, EngineObserver};
use vte::Parser;

const MAX_OSC_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct BoundedParser {
    vt: Parser,
    escape: bool,
    osc: Option<usize>,
}

// vte stays in Escape across C0 controls (except CAN/SUB), DEL and high bytes.
fn escaped(bytes: &[u8], previous: bool) -> bool {
    bytes
        .iter()
        .rev()
        .copied()
        .find(|b| matches!(b, 0x18 | 0x1a | 0x1b | 0x20..=0x7e))
        .map_or(previous, |b| b == 0x1b)
}

#[cfg(feature = "terminal-images")]
impl super::NativeEngine {
    pub(in super::super::super) fn in_osc(&self) -> bool {
        self.parser.osc.is_some()
    }
}

// The shared lifecycle tap closes a prompt at CAN/SUB. Forward only
// OSC 133 so cancelled commands cannot publish other partial payloads.
struct CancelledOsc<'a, O>(&'a mut O);

impl<O: EngineObserver> vte::Perform for CancelledOsc<'_, O> {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if matches!(params, [b"133", ..]) {
            self.0.osc(params);
        }
    }
}

impl BoundedParser {
    pub(super) fn advance_until_terminated(
        &mut self,
        p: &mut Dispatch<'_, impl EngineObserver>,
        input: &[u8],
    ) -> usize {
        self.feed(p, input, true)
    }

    pub(super) fn advance(&mut self, p: &mut Dispatch<'_, impl EngineObserver>, input: &[u8]) {
        self.feed(p, input, false);
    }

    fn feed(
        &mut self,
        p: &mut Dispatch<'_, impl EngineObserver>,
        input: &[u8],
        stop: bool,
    ) -> usize {
        p.stop_at_sync = stop;
        let mut bytes = input;
        while !bytes.is_empty() {
            // unhook() does not identify the byte that terminated DCS. A
            // later APC or CSI can hide intervening bytes from Perform.
            // Only a backslash immediately following ESC completes a query.
            if p.state.dcs.has_pending() {
                if bytes[0] == b'\\' {
                    self.vt.advance(p, &bytes[..1]);
                    self.escape = false;
                    bytes = &bytes[1..];
                    continue;
                }
                p.state.dcs.cancel_pending();
            }
            if let Some(len) = self.osc {
                let body = bytes
                    .iter()
                    .position(|b| matches!(b, 7 | 0x18 | 0x1a | 0x1b))
                    .unwrap_or(bytes.len());
                let total = len.saturating_add(body);
                if total <= MAX_OSC_BYTES {
                    self.vt.advance(p, &bytes[..body]);
                } else if len <= MAX_OSC_BYTES {
                    // Drop the allocation and the entire command, including its prefix.
                    self.vt = Parser::new();
                }
                bytes = &bytes[body..];
                let Some((&end, rest)) = bytes.split_first() else {
                    self.osc = Some(total);
                    break;
                };
                self.osc = None;
                if matches!(end, 0x18 | 0x1a) && total <= MAX_OSC_BYTES {
                    p.print_pending();
                    self.vt.advance(&mut CancelledOsc(p.observer), &bytes[..1]);
                    p.anchor();
                    bytes = rest;
                    continue;
                }
                if end == 7 && total > MAX_OSC_BYTES {
                    bytes = rest;
                    continue;
                }
                self.vt.advance(p, &bytes[..1]);
                self.escape = end == 0x1b;
                bytes = rest;
                continue;
            }

            // The common case needs only one vectorized search, including for SGR streams.
            let opener =
                memchr::memchr_iter(b']', bytes).find(|&at| escaped(&bytes[..at], self.escape));
            let part = &bytes[..opener.map_or(bytes.len(), |at| at + 1)];
            let n = self.vt.advance_until_terminated(p, part);
            self.escape = escaped(&part[..n], self.escape);
            bytes = &bytes[n..];
            if p.state.dcs.has_pending() {
                if part[..n].last() != Some(&0x1b) {
                    p.state.dcs.cancel_pending();
                }
                continue;
            }
            if n < part.len() {
                break;
            }
            if opener.is_some() {
                self.osc = Some(0);
            }
        }
        input.len() - bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_OSC_BYTES;
    use crate::{TerminalEngineKind, TerminalScreen};

    #[test]
    fn cancelled_osc_only_preserves_the_prompt_lifecycle() {
        for cancel in [0x18, 0x1a] {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0);
            s.process_bytes(b"\x1b]7;file:///original\x07\x1b]22;pointer\x07");
            let cwd = s.semantic_state().cwd;
            assert_eq!(
                cwd.as_ref().and_then(|dir| dir.path_str()),
                Some("/original")
            );
            s.drain_semantic_events();

            for command in [
                "22;?__current__",
                "22;text",
                "7;file:///partial",
                "9;9;/partial",
            ] {
                s.process_bytes(format!("\x1b]{command}").as_bytes());
                s.process_bytes(&[cancel]);
                assert!(s.drain_responses().is_empty(), "{command}");
                assert!(s.drain_semantic_events().is_empty(), "{command}");
                assert_eq!(s.semantic_state().cwd, cwd);
            }
            s.process_bytes(b"\x1b]22;?__current__\x07");
            assert_eq!(s.drain_responses(), [b"\x1b]22;pointer\x1b\\".to_vec()]);

            s.process_bytes(b"\x1b]133;A");
            s.process_bytes(&[cancel]);
            assert_eq!(
                s.semantic_state().command_phase,
                crate::TerminalCommandPhase::Prompt
            );
            assert_eq!(s.semantic_marks().len(), 1);
        }
    }

    #[test]
    fn cancelled_and_overlong_osc_cannot_publish_partial_payloads() {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0);
        s.process_bytes(b"\x1b]2;ok\x07\x1b]52;c;Zm9v\x18\x1b]2;cancelled\x1a\x1b");
        s.process_bytes(b"\x00]2;");
        for _ in 0..MAX_OSC_BYTES / 65536 {
            s.process_bytes(&[b'a'; 65536]);
        }
        s.process_bytes(b"ignored\x07visible\x1b[6n");
        assert_eq!(s.title().as_deref(), Some("ok"));
        assert!(s.drain_clipboard_events().is_empty());
        assert_eq!(s.drain_responses(), [b"\x1b[1;8R".to_vec()]);
        assert_eq!(s.text_lines(0, 1), ["visible"]);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn held_escape_completes_an_osc_but_can_cancels_it() {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0);
        s.process_bytes(b"\x1b]2;first\x1b");
        assert_eq!(s.title().as_deref(), Some("first"));
        s.process_bytes(b"\\\x1b]2;cancelled\x18\x1b]4;1;?\x1b");
        assert_eq!(s.title().as_deref(), Some("first"));
        let replies = s.drain_responses();
        assert_eq!(replies.len(), 1);
        assert!(replies[0].ends_with(b"\x1b\\"));
        s.process_bytes(b"\\ok");
        assert!(s.drain_responses().is_empty());
        assert_eq!(s.text_lines(0, 1), ["ok"]);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn discarded_apc_still_terminates_the_preceding_osc() {
        let input = b"\x1b]2;title\x1b_ignored\x1b\\ok";
        for split in 0..=input.len() {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0);
            s.process_bytes(&input[..split]);
            s.process_bytes(&input[split..]);
            assert_eq!(s.title().as_deref(), Some("title"), "split {split}");
            assert_eq!(s.text_lines(0, 1), ["ok"], "split {split}");
        }
    }

    #[test]
    fn fragmented_c1_does_not_replace_the_last_printed_character() {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0);
        s.process_bytes(b"a\xc2");
        s.process_bytes(b"\x94\x1b[2b");
        assert_eq!(s.text_lines(0, 1), ["aaa"]);
    }

    #[test]
    fn repeated_combining_marks_cannot_grow_one_cell_indefinitely() {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0);
        s.process_bytes(format!("a{}b", "\u{301}".repeat(8192)).as_bytes());
        assert_eq!(
            s.text_lines(0, 1),
            [format!("a{}b", "\u{301}".repeat(1024))]
        );
    }

    /// A PTY may split an unfinished UTF-8 scalar or control string anywhere. Mix
    /// real commands with arbitrary bytes, then force a reply and reflow the result.
    /// Seeds 810 and 15996 used to change REP's operand on a fragmented C1 control.
    #[test]
    fn malformed_native_streams_are_chunk_invariant() {
        const TOKENS: &[&[u8]] = &[
            b"\x1b[99999999999;",
            b"\x1b[",
            b"\x1bP$q",
            b"\x1b]4;1;?",
            b"\x1b]2;",
            b"\x1b\\",
            b"\x1b[?2027h",
            b"\x1b[0m",
            b"\x1b[?1049h",
            b"\x1b[?2026h",
            b"\x1bc",
            b"\x1b]52;c;",
            b"\x07",
            b"\x18",
            b"\x1a",
            "中".as_bytes(),
            "👩‍💻".as_bytes(),
            b"\x1b[155b",
        ];
        let count = std::env::var("TUI_LIPAN_VT_STRESS_SEEDS").map_or(256, |n| {
            n.parse::<u64>().expect("expected an unsigned seed count")
        });
        for seed in [810, 15996].into_iter().chain(1..=count) {
            let mut r = seed;
            let mut next = || {
                r ^= r << 13;
                r ^= r >> 7;
                r ^= r << 17;
                r
            };
            let mut data = Vec::new();
            for _ in 0..1 + next() % 48 {
                let x = next();
                if x.is_multiple_of(4) {
                    data.extend_from_slice(TOKENS[(next() % TOKENS.len() as u64) as usize]);
                } else {
                    data.push((x >> 8) as u8);
                }
            }
            let observe = |chunk| {
                let mut screen = TerminalScreen::with_engine(
                    TerminalEngineKind::Native,
                    1 + ((seed / 5) % 6) as u16,
                    1 + (seed % 17) as u16,
                    20,
                );
                for part in data.chunks(chunk) {
                    screen.process_bytes(part);
                }
                screen.process_bytes(b"\x1b\\\x1b[?2026l\x1b[6nZ");
                let frame = screen.capture_frame();
                let wraps = screen.render_snapshot().wrapped_rows;
                let history = screen.text_lines(0, screen.total_text_lines());
                screen.resize(4, 3);
                screen.resize(1, 1);
                (
                    frame,
                    wraps,
                    history,
                    screen.title(),
                    screen.drain_responses(),
                    screen.drain_clipboard_events(),
                    screen.export_replay_bytes(),
                )
            };
            let chunk = 1 + (seed % 9) as usize;
            assert_eq!(
                observe(chunk),
                observe(usize::MAX),
                "seed={seed} chunk={chunk} bytes={data:02x?}"
            );
        }
    }
}
