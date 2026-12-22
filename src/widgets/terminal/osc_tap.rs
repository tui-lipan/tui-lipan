//! One pass over PTY output for the OSC sequences a screen answers itself: program status
//! (OSC 7501), program resume (OSC 7577), and the OSC 133 prompts that end status records.
//!
//! The engine parses the same bytes for display; this pass reads the original wire bytes, which
//! the protocols' limits and `mac` are defined over.

use super::program_resume::ProgramResumeTap;
use super::program_status::ProgramStatusStore;

/// The stores one pass reports into.
pub(super) struct OscTargets<'a> {
    pub status: &'a mut ProgramStatusStore,
    pub resume: &'a mut ProgramResumeTap,
}

impl OscTargets<'_> {
    // Enablement changes reset wire state. An empty disabled status store
    // has no lifecycle work, and without a token there is no resume report.
    pub fn active(&self) -> bool {
        self.status.enabled || !self.status.records.is_empty() || self.resume.enabled()
    }
}

/// The terminal's own reading of the OSC protocols it implements beside the engine.
///
/// A bounded wire scanner is necessary because the parser removes C0 bytes before OSC dispatch and
/// dispatches on ESC before verifying ST. Limits apply to the original sequence, not that payload.
#[derive(Debug, Default)]
pub(super) struct OscTap {
    mode: WireMode,
    body: Vec<u8>,
    bytes: usize,
    // The parser ignores C0 bytes in OSC 133; keep its prefix separate from the raw OSC 7501 body.
    prompt_prefix: [u8; 6],
    prompt_prefix_len: usize,
}

#[derive(Debug, Default, Clone, Copy)]
enum WireMode {
    #[default]
    Ground,
    Escape,
    Intermediate,
    Csi,
    String,
    StringEscape,
    Osc,
    OscEscape,
}

impl OscTap {
    // With both observers clear of string controls, style changes,
    // character set designations and keypad switches cannot report or
    // reset anything. ESC supersedes even an incomplete CSI or designation,
    // so only the last one determines the state for the next read.
    pub(super) fn skip_display_controls(
        &mut self,
        bytes: &[u8],
        last_escape: Option<usize>,
    ) -> bool {
        use WireMode::{Csi, Ground, Intermediate};
        if !matches!(self.mode, Ground | Csi | Intermediate) {
            return false;
        }
        let tail = match last_escape {
            Some(last) => {
                let Some(&next) = bytes.get(last + 1) else {
                    return false;
                };
                let mode = match next {
                    b'[' => Csi,
                    b' '..=b'/' => Intermediate,
                    b'=' | b'>' => Ground,
                    _ => return false,
                };
                // Compare adjacent bytes in parallel on escape-heavy reads.
                let pairs = bytes[..last].iter().zip(&bytes[1..]);
                if pairs.fold(false, |found, (&a, &b)| {
                    let display =
                        (b == b'[') | (b' '..=b'/').contains(&b) | (b'='..=b'>').contains(&b);
                    found | ((a == 0x1b) & !display)
                }) {
                    return false;
                }
                self.mode = mode;
                &bytes[last + 2..]
            }
            None => bytes,
        };
        let start = match self.mode {
            Ground => return true,
            Csi => 0x40,
            _ => 0x30,
        };
        if tail.iter().any(|b| (start..=0x7e).contains(b)) {
            self.mode = Ground;
        }
        true
    }

    pub fn scan(&mut self, bytes: &[u8], to: &mut OscTargets<'_>) -> Vec<usize> {
        let mut replies = Vec::new();
        if !to.active() {
            return replies;
        }
        let mut i = 0;
        while i < bytes.len() {
            if matches!(self.mode, WireMode::Ground) {
                let Some(offset) = memchr::memchr(0x1b, &bytes[i..]) else {
                    break;
                };
                i += offset;
            }
            let byte = bytes[i];
            if self.step(byte, to) {
                replies.push(i + 1);
            }
            i += 1;
        }
        replies
    }

    fn step(&mut self, byte: u8, to: &mut OscTargets<'_>) -> bool {
        use WireMode::*;
        match self.mode {
            // scan() only calls a ground step after locating ESC.
            Ground => self.mode = Escape,
            Escape => self.escape(byte, to),
            Intermediate | Csi => {
                let start = if matches!(self.mode, Csi) { 0x40 } else { 0x30 };
                self.end_control(byte, start);
            }
            String | StringEscape => self.string_byte(byte, to),
            Osc | OscEscape => return self.osc_step(byte, to),
        }
        false
    }

    fn string_byte(&mut self, byte: u8, to: &mut OscTargets<'_>) {
        if matches!(self.mode, WireMode::StringEscape) {
            self.mode = WireMode::Ground;
            if byte != b'\\' {
                self.escape(byte, to);
            }
        } else if byte == 0x1b {
            self.mode = WireMode::StringEscape;
        }
    }

    fn osc_step(&mut self, byte: u8, to: &mut OscTargets<'_>) -> bool {
        if !matches!(self.mode, WireMode::OscEscape) {
            return self.osc_byte(byte, to);
        }
        self.bytes = self.bytes.saturating_add(1);
        self.mode = WireMode::Ground;
        if byte == b'\\' {
            return self.finish(to);
        }
        self.escape(byte, to);
        false
    }

    fn end_control(&mut self, byte: u8, final_start: u8) {
        if byte == 0x1b {
            self.mode = WireMode::Escape;
        } else if (final_start..=0x7e).contains(&byte) {
            self.mode = WireMode::Ground;
        }
    }

    fn osc_byte(&mut self, byte: u8, to: &mut OscTargets<'_>) -> bool {
        self.bytes = self.bytes.saturating_add(1);
        // The parser dispatches OSC 133 at any OSC ending, even before ESC is confirmed as ST.
        if matches!(byte, 7 | 0x1b | 0x18 | 0x1a) {
            self.finish_prompt(to);
        }
        match byte {
            7 => {
                self.mode = WireMode::Ground;
                return self.finish(to);
            }
            0x1b => self.mode = WireMode::OscEscape,
            0x18 | 0x1a => self.mode = WireMode::Ground,
            _ => self.collect_osc_byte(byte),
        }
        false
    }

    fn collect_osc_byte(&mut self, byte: u8) {
        if self.bytes <= 4096 {
            self.body.push(byte);
        }
        if byte >= 0x20 && self.prompt_prefix_len < self.prompt_prefix.len() {
            self.prompt_prefix[self.prompt_prefix_len] = byte;
            self.prompt_prefix_len += 1;
        }
    }

    fn escape(&mut self, byte: u8, to: &mut OscTargets<'_>) {
        use WireMode::*;
        self.mode = match byte {
            b']' => {
                self.body.clear();
                self.bytes = 2;
                self.prompt_prefix_len = 0;
                Osc
            }
            b'[' => Csi,
            b'P' | b'_' | b'X' | b'^' => String,
            b'c' => {
                to.status.reset();
                Ground
            }
            0x20..=0x2f => Intermediate,
            0x1b => Escape,
            _ => Ground,
        };
    }

    fn finish(&self, to: &mut OscTargets<'_>) -> bool {
        if let Some(body) = self.body.strip_prefix(b"7501;") {
            if !to.status.enabled || self.bytes > 4096 {
                return false;
            }
            if body == b"?" {
                return true;
            }
            to.status.report(body);
        } else if let Some(body) = self.body.strip_prefix(b"7577;") {
            // A report cut short or longer than the buffer is ignored whole, never read in part:
            // its `mac` could not be checked over the bytes the program sent.
            if self.bytes <= crate::program_resume::MAX_SEQUENCE_BYTES {
                to.resume.report(body);
            }
        }
        false
    }

    fn finish_prompt(&self, to: &mut OscTargets<'_>) {
        if matches!(
            &self.prompt_prefix[..self.prompt_prefix_len],
            b"133;A" | b"133;A;"
        ) {
            to.status.clear_active();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program_resume::{
        ProgramResume, ProgramResumeAction, ProgramResumeToken, encode_clear, encode_report,
    };
    use crate::widgets::terminal::{ProgramResumeEvent, TerminalScreen};

    fn targets<'a>(
        status: &'a mut ProgramStatusStore,
        resume: &'a mut ProgramResumeTap,
    ) -> OscTargets<'a> {
        OscTargets { status, resume }
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn resume_screen(token: &ProgramResumeToken) -> TerminalScreen {
        let mut screen = TerminalScreen::new(24, 80, 100);
        screen.set_program_resume_token(Some(token.clone()));
        screen
    }

    fn report(token: &ProgramResumeToken) -> (ProgramResume, Vec<u8>) {
        let resume = ProgramResume::new(["lazygit", "-p", "/src/project"]);
        let bytes = encode_report(&resume, 4242, now(), token).unwrap();
        (resume, bytes)
    }

    #[test]
    fn program_status_disabled_empty_store_skips_scanning() {
        let mut scanner = OscTap::default();
        let mut store = ProgramStatusStore::default();
        let mut resume = ProgramResumeTap::default();
        assert!(
            scanner
                .scan(
                    b"\x1b]7501;state=work",
                    &mut targets(&mut store, &mut resume)
                )
                .is_empty()
        );
        assert!(matches!(scanner.mode, WireMode::Ground));
        assert!(scanner.body.is_empty());
        assert_eq!(scanner.bytes, 0);
        store.enabled = true;
        scanner.scan(
            b"\x1b]7501;state=working\x07",
            &mut targets(&mut store, &mut resume),
        );
        store.enabled = false;
        scanner.scan(b"\x1b]133;A\x07", &mut targets(&mut store, &mut resume));
        assert!(store.records.is_empty());
        let bytes = scanner.bytes;
        scanner.scan(
            b"\x1b]7501;state=work",
            &mut targets(&mut store, &mut resume),
        );
        assert!(matches!(scanner.mode, WireMode::Ground));
        assert_eq!(scanner.bytes, bytes);
    }

    /// A report reaches the host whole however the PTY reads split it, with either terminator,
    /// beside the program status it shares the pass with.
    #[test]
    fn a_resume_report_split_across_reads_is_verified_once() {
        let token = ProgramResumeToken::generate().unwrap();
        let (resume, bytes) = report(&token);
        let mut screen = resume_screen(&token);
        screen.set_program_status_enabled(true);
        screen.set_drag_and_drop_enabled(true);
        screen.process_bytes(b"\x1b[31mhello\x1b[");
        screen.process_bytes(b"0m\x1b(B\x1b=\x1b>\x1b(");
        screen.process_bytes(b"B");
        for chunk in bytes.chunks(7) {
            screen.process_bytes(chunk);
        }
        let mut bel = encode_clear(4242, now(), &token);
        bel.truncate(bel.len() - 2);
        bel.push(0x07);
        screen.process_bytes(&[b"\x1b]7501;state=working\x07".as_slice(), &bel].concat());
        let events = screen.drain_program_resume_events();
        let actions: Vec<_> = events
            .iter()
            .map(|event| match event {
                ProgramResumeEvent::Verified(report) => (report.pid, report.action.clone()),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            actions,
            [
                (4242, ProgramResumeAction::Set(resume)),
                (4242, ProgramResumeAction::Clear)
            ]
        );
        assert_eq!(screen.program_status_snapshot().records.len(), 1);
        assert!(screen.drain_program_resume_events().is_empty());
    }

    /// Output replayed into a screen with no token, or signed with another pane's token, can
    /// never produce a report: that is what keeps restored history and followers inert.
    #[test]
    fn reports_need_this_screens_token_and_must_fit_the_buffer() {
        let token = ProgramResumeToken::generate().unwrap();
        let (_, bytes) = report(&token);
        let mut passive = TerminalScreen::new(24, 80, 100);
        passive.process_bytes(&bytes);
        assert!(passive.drain_program_resume_events().is_empty());

        let mut other = resume_screen(&ProgramResumeToken::generate().unwrap());
        other.process_bytes(&bytes);
        assert!(other.drain_program_resume_events().is_empty());

        // Signed correctly, but longer than this terminal buffers: ignored whole.
        let mut screen = resume_screen(&token);
        let sign = |arg: &str| {
            use base64::Engine;
            let arg = base64::engine::general_purpose::STANDARD.encode(arg);
            let body = format!("pid=1:time={}:argv=eA==,{arg}", now());
            crate::program_resume::seal(body.as_bytes(), &token)
        };
        let fits = sign(&"y".repeat(2900));
        let too_long = sign(&"y".repeat(3100));
        assert!(fits.len() <= crate::program_resume::MAX_SEQUENCE_BYTES);
        assert!(too_long.len() > crate::program_resume::MAX_SEQUENCE_BYTES);
        screen.process_bytes(&too_long);
        assert!(screen.drain_program_resume_events().is_empty());
        screen.process_bytes(&fits);
        assert_eq!(screen.drain_program_resume_events().len(), 1);
    }
}
