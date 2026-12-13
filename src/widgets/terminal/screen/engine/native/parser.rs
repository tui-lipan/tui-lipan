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
                    // The shared lifecycle tap closes a prompt at CAN/SUB.
                    // Keep semantic observations in sync without dispatching
                    // a partial title, clipboard write or terminal query.
                    p.print_pending();
                    self.vt.advance(&mut p.semantic(), &bytes[..1]);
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
}
