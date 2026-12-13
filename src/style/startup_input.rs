//! What the user types while startup is still asking the host questions.
//!
//! Before the input reader takes the terminal, startup reads it to collect the host's answers: the
//! capability probe, the color query, the image query, and a final sweep for answers that arrived
//! late. Anything typed or clicked meanwhile lands in those same reads. Discarding it all loses the
//! user's first keys, and passing it all on hands the app raw replies - a kitty graphics answer
//! decodes as an Alt chord followed by typed text. So each read is split: the host's replies go to
//! whoever asked, everything else is kept here, and the input reader starts by replaying it.

use std::sync::Mutex;

static KEPT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Drop anything an earlier run kept and never handed on.
pub(crate) fn forget() {
    if let Ok(mut kept) = KEPT.lock() {
        kept.clear();
    }
}

/// Keep input read during startup, in order, for the input reader.
pub(crate) fn keep(input: &[u8]) {
    if input.is_empty() {
        return;
    }
    if let Ok(mut kept) = KEPT.lock() {
        kept.extend_from_slice(input);
    }
}

/// The kept input's tie to a run that is starting: if the start fails, the input goes with it.
///
/// Held for the whole of terminal entry and handed over only once entry succeeds, after which the
/// input reader takes the input and a run's end drops whatever it did not. A start that fails at any
/// point in between - a terminal refused for its charset, a mode change it rejected - drops it here,
/// so it can never become the first input of another run later in the same process.
pub(crate) struct Claim {
    handed_over: bool,
}

impl Claim {
    pub(crate) fn new() -> Self {
        Self { handed_over: false }
    }

    /// The start succeeded; the input is the run's now.
    pub(crate) fn hand_over(mut self) {
        self.handed_over = true;
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.handed_over {
            forget();
        }
    }
}

/// Everything kept so far, for the input reader to decode before anything it reads itself.
pub(crate) fn take() -> Vec<u8> {
    KEPT.lock()
        .map(|mut kept| std::mem::take(&mut *kept))
        .unwrap_or_default()
}

/// The parts of what startup read from the terminal.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Split {
    /// Answers to questions put to the host, in arrival order.
    pub(crate) replies: Vec<u8>,
    /// Everything else: keys, clicks, pastes, focus changes.
    pub(crate) input: Vec<u8>,
}

/// Separate the host's replies from the user's input in bytes read during startup.
///
/// A reply is recognised by a shape no key or pointer report has:
/// - `CSI ?` and `CSI >` sequences: device attributes, mode and keyboard-flag reports;
/// - CSI sequences ending in `t` (window and cell sizes), `n` (status) or `R` (cursor position).
///   The legacy encoding of F3 with a modifier shares the `R` shape, but no reader could deliver
///   it: the input decoder reads every `CSI … R` as a cursor report, during startup or after;
/// - OSC, DCS and APC strings: colors, capabilities and graphics answers.
///
/// A sequence cut off at the end is kept as input. Its remainder is still on its way, and the input
/// reader puts the two halves back together - and drops the whole if it was a reply after all.
pub(crate) fn split(bytes: &[u8]) -> Split {
    let mut split = Split::default();
    let mut frames = crate::backend::unix_input::Framer::for_startup();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if frames.restarts(byte) {
            split.input.extend_from_slice(&bytes[start..index]);
            start = index;
        }
        frames.advance(byte);
        if !frames.at_input_boundary() {
            continue;
        }
        let frame = &bytes[start..=index];
        let reply = match frame {
            [27, b'[', b'?' | b'>', ..] => true,
            [27, b'[', b'M', ..] => false, // X10 coordinates may look like a CSI final byte.
            [27, b'[', .., b't' | b'n' | b'R'] => true,
            [27, b']' | b'P' | b'_', ..] => true,
            _ => false,
        };
        if reply {
            split.replies.extend_from_slice(frame);
        } else {
            split.input.extend_from_slice(frame);
        }
        start = index + 1;
    }
    split.input.extend_from_slice(&bytes[start..]);
    split
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_go_one_way_and_input_the_other() {
        let read = b"a\x1b[?62;22c\x1b[<0;11;6M\x1b[12;1R\x1b[6;20;10t\r\
            \x1b]11;rgb:0000/0000/0000\x07\x1b_Gi=31;OK\x1b\\\x1b[A\x1b[?1016;2$y\x1b[0n\x1bx";
        let split = split(read);
        assert_eq!(
            split.input, b"a\x1b[<0;11;6M\r\x1b[A\x1bx",
            "keys, a click, Enter and an Alt chord are input"
        );
        assert_eq!(
            split.replies,
            b"\x1b[?62;22c\x1b[12;1R\x1b[6;20;10t\x1b]11;rgb:0000/0000/0000\x07\x1b_Gi=31;OK\x1b\\\
            \x1b[?1016;2$y\x1b[0n"
        );
    }

    #[test]
    fn replies_inside_startup_paste_stay_literal() {
        let pasted = b"\x1b[200~\x1b]10;rgb:0/0/0\x07\x1b[?1016;1$y\x1b[201~";
        for end in 0..=pasted.len() {
            assert_eq!(split(&pasted[..end]).input, &pasted[..end]);
        }
    }

    #[test]
    fn a_sequence_cut_off_is_kept_for_the_reader_to_finish() {
        assert_eq!(
            split(b"x\x1b[?62;2"),
            Split {
                replies: Vec::new(),
                input: b"x\x1b[?62;2".to_vec(),
            }
        );
        assert_eq!(split(b"\x1b").input, b"\x1b", "a lone escape is a key");
        assert_eq!(split(b"\x1b_Gi=31").input, b"\x1b_Gi=31");
    }

    #[test]
    fn an_alt_bracket_chord_is_not_taken_for_a_sequence() {
        let split = split(b"\x1b[\x1b[?1c");
        assert_eq!(split.input, b"\x1b[");
        assert_eq!(split.replies, b"\x1b[?1c");
    }

    #[test]
    fn legacy_alt_shortcuts_stay_input_alongside_startup_replies() {
        let result = split(b"\x1bX\x1b^\x1b_Gi=31;OK\x1b\\\x1b_a");
        assert_eq!(result.input, b"\x1bX\x1b^\x1b_a");
        assert_eq!(result.replies, b"\x1b_Gi=31;OK\x1b\\");
    }

    /// Why `CSI … R` can be counted a reply without losing a key: the live decoder
    /// reads it as a cursor report too, so legacy Shift+F3 never reaches an app by any route. If
    /// that changes, so should [`split`].
    #[test]
    fn decoder_reads_a_legacy_modified_f3_as_a_cursor_report() {
        use crate::backend::unix_input::{Decoder, Report};
        let mut decoder = Decoder::default();
        assert!(
            b"\x1b[1;2R"
                .iter()
                .any(|&byte| matches!(decoder.advance(byte), Some(Report::Cursor(1, 0))))
        );
        assert_eq!(split(b"\x1b[1;2R").replies, b"\x1b[1;2R");
    }

    #[test]
    fn kept_input_is_handed_on_once() {
        forget();
        keep(b"ab");
        keep(b"");
        keep(b"\x1b[A");
        assert_eq!(take(), b"ab\x1b[A");
        assert!(take().is_empty());
        keep(b"stale");
        forget();
        assert!(take().is_empty());

        // In one test with the above: the kept input is process-wide.
        keep(b"typed before a start that failed");
        drop(Claim::new());
        assert!(
            take().is_empty(),
            "a failed start leaves nothing for a later run"
        );
        keep(b"ls");
        Claim::new().hand_over();
        assert_eq!(
            take(),
            b"ls",
            "a start that succeeded keeps it for its reader"
        );
    }
}
