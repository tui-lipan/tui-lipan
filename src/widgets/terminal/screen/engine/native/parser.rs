//! Bound vte's growable OSC buffer even when a child never ends the string.
//! Route only known printable runs around vte. Keep fragmented sequences in vte.
use super::{Dispatch, EngineObserver};
use vte::Parser;

const MAX_OSC_BYTES: usize = 4 * 1024 * 1024;
/// Longest escape sequence carried over to the next read.
pub(super) const STASH: usize = 64;
/// The shortest read for which the styled history batch pays its setup.
/// Shorter reads print their few records directly.
const MIN_BATCH_BYTES: usize = 256;

#[derive(Default)]
pub(super) struct BoundedParser {
    vt: Parser,
    // At initialization and after complete runs we know the parser is
    // in Ground. Once vte consumes arbitrary bytes, require proof again.
    needs_probe: bool,
    escape: bool,
    osc: Option<usize>,
    // An escape sequence cut by the end of a read, never shown to vte.
    pub(super) stash: Vec<u8>,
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

// Scan complete words of ASCII in long runs. For each low seven-bit
// byte, adding 1 detects DEL, adding 96 detects the printable range.
// The high bit of the original byte excludes non-ASCII and any carry
// across lanes can only occur in a word we already have to reject.
#[inline]
fn ascii_prefix(bytes: &[u8]) -> usize {
    let mut i = 0;
    if bytes.len() >= 16 && (32..127).contains(&bytes[0]) {
        for &chunk in bytes.as_chunks::<8>().0 {
            let b = u64::from_ne_bytes(chunk);
            let invalid =
                b | b.wrapping_add(0x0101010101010101) | !b.wrapping_add(0x6060606060606060);
            if invalid & 0x8080808080808080 != 0 {
                break;
            }
            i += 8;
        }
    }
    i + bytes[i..]
        .iter()
        .take_while(|&&b| (32..127).contains(&b))
        .count()
}

/// A proper prefix of a sequence that `ground_step` accepts, other than OSC.
pub(super) fn partial(bytes: &[u8]) -> bool {
    match bytes {
        [0x1b] => true,
        [0x1b, b' '..=b'/'] => true,
        [0x1b, b'[', rest @ ..] => {
            let rest = match rest {
                [b'<'..=b'?', tail @ ..] => tail,
                _ => rest,
            };
            let params = rest
                .iter()
                .position(|b| !matches!(b, b'0'..=b'9' | b';' | b':'))
                .unwrap_or(rest.len());
            rest[params..].len() <= 2 && rest[params..].iter().all(|b| matches!(b, b' '..=b'/'))
        }
        _ => false,
    }
}

/// Length of a prefix that vte consumes from Ground and leaves it in Ground:
/// a C0 control other than CAN, SUB or ESC, RIS, or a complete CSI with an
/// optional private marker, numeric parameters and a final byte, or a
/// bounded OSC ending in BEL or ST. Use the streaming parser otherwise.
/// Also flag plain SGR. A private marker counts as an intermediate
/// in vte, even on sequences ending in `m` (modifyOtherKeys).
#[inline]
fn ground_step(bytes: &[u8]) -> Option<(usize, bool)> {
    // DEL reaches vte's print callback, which can buffer it as ASCII.
    // Keep that byte and the text after it together on the scalar path.
    let &first = bytes.first()?;
    if first != 0x1b {
        return matches!(first, 0x00..=0x17 | 0x19 | 0x1c..=0x1f).then_some((1, false));
    }
    match *bytes.get(1)? {
        b'[' => {
            let rest = &bytes[2..];
            let &b0 = rest.first()?;
            let marker = (b'<'..=b'?').contains(&b0);
            let mut n = usize::from(marker);
            while n < rest.len() && (b'0'..=b';').contains(&rest[n]) {
                n += 1;
            }
            let b = *rest.get(n)?;
            if !marker && (0x40..=0x7e).contains(&b) {
                return Some((n + 3, b == b'm'));
            }
            // Up to two intermediates (vte's limit), as in DECSCUSR `CSI 2 SP q`.
            for _ in 0..2 {
                if !(b' '..=b'/').contains(&rest[n]) {
                    break;
                }
                n += 1;
                rest.get(n)?;
            }
            (0x40..=0x7e).contains(&rest[n]).then_some((n + 3, false))
        }
        b']' => {
            // Keep batching around hyperlinks. Only BEL and a complete ST
            // may return us to Ground. Leave cancellations, partial strings
            // and oversized commands to the bounded streaming path.
            let body = &bytes[2..];
            let n = body.iter().take(MAX_OSC_BYTES + 1).position(|&b| b < 32)?;
            match &body[n..] {
                [7, ..] => Some((n + 3, false)),
                [0x1b, b'\\', ..] => Some((n + 4, false)),
                _ => None,
            }
        }
        // Complete two- or three-byte escapes (RIS, charset designation,
        // DECSC, DECRC, keypad modes, IND, NEL, RI) end in Ground. Strings
        // (DCS, SOS, PM, APC) and ST stay out.
        b'0'..=b'O' | b'Q'..=b'W' | b'Y' | b'Z' | b'`'..=b'~' => Some((2, false)),
        b' '..=b'/' => bytes
            .get(2)
            .is_some_and(|&b| (b'0'..=b'~').contains(&b))
            .then_some((3, false)),
        _ => None,
    }
}

#[cfg(feature = "terminal-core-images")]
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
    pub(super) fn in_ground(&self) -> bool {
        !self.needs_probe
    }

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

    /// Complete an escape sequence that the previous read cut short and
    /// return the rest of `bytes`. vte never saw the stash, so it is still
    /// in Ground. Reuse its capacity across fragmented escape sequences.
    pub(super) fn join_stash<'b, O: EngineObserver>(
        &mut self,
        d: &mut Dispatch<'_, O>,
        bytes: &'b [u8],
    ) -> &'b [u8] {
        let mut joined = std::mem::take(&mut self.stash);
        let old = joined.len();
        joined.extend_from_slice(&bytes[..bytes.len().min(STASH)]);
        let rest = if !d.state.sync
            && let Some((len, sgr)) = ground_step(&joined)
        {
            if sgr {
                d.state.apply_sgr(&joined[2..len - 1]);
            } else {
                let tail = self.ingest_runs(d, &joined[..len]);
                debug_assert!(tail.is_empty());
            }
            &bytes[len - old..]
        } else if !d.state.sync && joined.len() <= STASH && partial(&joined) {
            self.stash = joined;
            return &[];
        } else {
            // Hand the original bytes to vte in order, as before stashing.
            let read = self.advance_until_terminated(d, &joined[..old]);
            debug_assert_eq!(read, old);
            bytes
        };
        joined.clear();
        self.stash = joined;
        rest
    }

    // Start and finish in Ground. Deliver printable runs directly instead
    // of dispatching one callback per scalar. Only complete styles, edits
    // and cursor visibility commands can bypass vte here.
    pub(super) fn ingest_runs<'a>(
        &mut self,
        p: &mut Dispatch<'_, impl EngineObserver>,
        mut bytes: &'a [u8],
    ) -> &'a [u8] {
        self.needs_probe = false;
        // Bytes and logical row number at the start of a printable
        // record on a freshly scrolled bottom row.
        let mut line: Option<(&[u8], usize)> = None;
        // Whether the record before the next CRLF printed Unicode. The
        // next one most likely does too, so skip the styled batch then.
        let mut unicode = false;
        let batch = bytes.len() >= MIN_BATCH_BYTES;
        loop {
            if bytes.first() != Some(&0x1b) {
                let count = ascii_prefix(bytes);
                if bytes.get(count).is_some_and(|b| !b.is_ascii()) {
                    let end = bytes[count..]
                        .iter()
                        .position(|&b| b < 32 || b == 127)
                        .map_or(bytes.len(), |pos| count + pos);
                    // Keep the printable prefix of a truncated read. Hand
                    // the entire remaining tail to vte once, even on an
                    // invalid byte followed by another long printable run.
                    let text = match str::from_utf8(&bytes[..end]) {
                        Ok(text) => text,
                        Err(err) => {
                            let Ok(prefix) = str::from_utf8(&bytes[..err.valid_up_to()]) else {
                                return bytes;
                            };
                            prefix
                        }
                    };
                    // C1 controls must reach vte's execute callback.
                    if text.as_bytes().contains(&0xc2) && text.chars().any(char::is_control) {
                        return bytes;
                    }
                    p.state.print_unicode(text);
                    unicode = true;
                    bytes = &bytes[text.len()..];
                } else if count > 0 {
                    p.state.print_ascii(&bytes[..count]);
                    bytes = &bytes[count..];
                }
            }
            if let Some(next) = bytes.strip_prefix(b"\r\n") {
                let mut rest = next;
                if let Some((start, row)) = line {
                    let record = &start[..start.len() - next.len()];
                    if record.len() >= 32 && next.starts_with(record) {
                        rest = p.state.repeat_record(record, next, row);
                    }
                }
                p.state.relative(0, -(p.state.screen.grid.x as isize));
                let bottom = p.state.screen.grid.y + 1 == p.state.bottom;
                p.state.index(true);
                // Only a full scroll with the default pen guarantees a blank
                // line and a known initial style for the next record.
                line = (bottom && p.state.screen.pen == super::Cell::default()).then(|| {
                    (
                        rest,
                        p.state.screen.grid.history_size() + p.state.step.evicted,
                    )
                });
                bytes = rest;
                if !std::mem::take(&mut unicode) && batch && bottom {
                    let n = p.state.ingest_styled(rest);
                    if n > 0 {
                        bytes = &rest[n..];
                        line = None;
                    }
                }
            } else if let Some((len, plain_sgr)) = ground_step(bytes) {
                if plain_sgr {
                    p.print_pending();
                    p.state.apply_sgr(&bytes[2..len - 1]);
                    bytes = &bytes[len..];
                    continue;
                }
                // Only print and SGR are side-effect free on repetition.
                line = None;
                // Synchronized output toggles have no program-mode side
                // effects; preserve private CSI anchor ordering directly.
                if len == 8 && &bytes[..7] == b"\x1b[?2026" && matches!(bytes[7], b'h' | b'l') {
                    p.print_pending();
                    p.state.dcs.cancel_pending();
                    p.anchor();
                    p.state.sync = bytes[7] == b'h';
                    bytes = &bytes[8..];
                    if p.state.sync {
                        return bytes;
                    }
                    continue;
                }
                // vte consumes all other complete sequences and returns to
                // Ground. Synchronized output must return to the hold buffer.
                if !p.edit_csi(&bytes[..len]) {
                    self.vt.advance(p, &bytes[..len]);
                }
                bytes = &bytes[len..];
                if p.state.sync {
                    return bytes;
                }
            } else {
                return bytes;
            }
        }
    }

    fn feed(
        &mut self,
        p: &mut Dispatch<'_, impl EngineObserver>,
        input: &[u8],
        stop: bool,
    ) -> usize {
        self.needs_probe = true;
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
    fn styled_streams_preserve_archive_colors_after_eviction_and_reflow() {
        let line = "\x1b[1;31mwarn\x1b[0m log \x1b[4:3;38;5;202m tail  \x1b[m\r\n";
        // EL on an empty row bypasses the styled history batch.
        // Single-byte chunks also exercise the scalar parser.
        let reference = format!("\x1b[K{line}").repeat(40);
        let stream = line.repeat(40);
        let run = |input: &str, size| {
            let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 24, 20);
            for part in input.as_bytes().chunks(size) {
                screen.process_bytes(part);
            }
            // Invalidate a styled row with an overwrite, then archive it.
            screen.process_bytes(b"\x1b[1A\x1b[3Gx\x1b[3;1H\r\n\r\n");
            let replay = screen.export_replay_bytes();
            screen.resize(4, 9);
            (replay, screen.export_replay_bytes(), screen.capture_frame())
        };
        let expected = run(&reference, 1);
        for size in [1, 128, 257, stream.len()] {
            assert_eq!(run(&stream, size), expected, "read size {size}");
        }
    }

    #[test]
    fn repeated_styled_rows_preserve_replies_scrollback_and_rep() {
        let line = "\x1b[31mfoo\x1b[0;32mbar\x1b[38;2;127;0;255m!\x1b[m\r\n";
        for (height, width, limit) in [
            (1, 7, 0),
            (1, 7, 3),
            (3, 7, 5),
            (4, 6, 8),
            (2, 20, 50),
            (7, 3, 29),
            (7, 6, 80),
            (5, 6, 0),
            (5, 6, 1),
        ] {
            let run = |size| {
                let mut s =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, height, width, limit);
                s.process_bytes(b"old\r\nrow\r\nmore\r\n");
                s.set_scrollback(1);
                let mut input = line.repeat(17);
                input.push_str("\x1b[2b\x1b[6n\r\n");
                // The record includes wide wrap padding, an emoji cluster
                // and a colored wrap. Preserve its initial and trailing rows
                // when the viewport holds a partial record at its top.
                input.push_str("\x1b[?2027h");
                input.push_str(&"fooxx終\x1b[44m👩🏽‍💻abcde\x1b[m\r\n".repeat(17));
                input.push_str("\x1b[2b\x1b[6n\r\n");
                // A query in the middle must still run once per copy.
                input.push_str(&line.replace("foo", "foo\x1b[6n").repeat(9));
                for part in input.as_bytes().chunks(size) {
                    s.process_bytes(part);
                }
                let replies = s.drain_responses();
                assert_eq!(replies.len(), 11);
                let before = (
                    s.capture_frame(),
                    s.export_replay_bytes(),
                    s.scrollback_offset(),
                    s.scrollback_lineage(),
                );
                s.resize(3, 5);
                (before, replies, s.export_replay_bytes())
            };
            let expected = run(1);
            for size in [83, 256, 4096] {
                assert_eq!(
                    run(size),
                    expected,
                    "{height}x{width} with {limit} rows, chunk {size}"
                );
            }
        }
    }

    #[test]
    fn mixed_runs_preserve_width_marks_and_repeat_across_reads() {
        let line = "👩🏽‍💻e\u{301}漢字\x1b[34mé𝟙\x1b[0ma\u{94}\x1b[2b\r\n";
        // Overwrite a wide glyph, then exercise wrapping, long runs,
        // malformed UTF-8, C1 controls and the last printed operand.
        let mut input = b"x".to_vec();
        input.extend("文書 e\u{301} 👩🏽‍💻 ".repeat(12).as_bytes());
        // GB11 joins only after an eligible pictograph, optional marks
        // and one ZWJ. Exercise VS15 width changes and the lookback cap.
        input.extend("👩🏿‍🦯‍➡️ 👩‍‍💻 👨‍👨‍👧‍👦 ⚡︎".repeat(4).as_bytes());
        for len in [31, 32, 33] {
            input.extend(format!(" 👩{}\u{200d}💻\x1b[2b", "\u{301}".repeat(len)).as_bytes());
        }
        input.extend_from_slice(b"\xe2\x82!");
        input.extend(line.repeat(8).as_bytes());
        for width in [1, 7, 42] {
            for cluster in [false, true] {
                let run = |n| {
                    let mut screen =
                        TerminalScreen::with_engine(TerminalEngineKind::Native, 4, width, 16)
                            .with_grapheme_clustering(cluster);
                    screen.process_bytes("a界\x1b[H".as_bytes());
                    for bytes in input.chunks(n) {
                        screen.process_bytes(bytes);
                    }
                    screen.process_bytes(b"\x1b[2b\x1b[6n");
                    (
                        screen.export_replay_bytes(),
                        screen.capture_frame(),
                        screen.drain_responses(),
                    )
                };
                let expected = run(1);
                for size in [15, 16, 63, 64, 128, 257, input.len()] {
                    assert_eq!(
                        run(size),
                        expected,
                        "read {size}, width {width}, clustering {cluster}"
                    );
                }
            }
        }
    }

    #[test]
    fn del_stays_before_following_printable_text_in_large_reads() {
        let input = b"\x0c\x7f&\x1b[0m".repeat(24);
        let run = |read| {
            let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 6, 17, 24);
            for chunk in input.chunks(read) {
                screen.process_bytes(chunk);
            }
            screen.export_replay_bytes()
        };
        assert_eq!(run(input.len()), run(5));
    }

    #[test]
    fn clustered_runs_break_after_complete_flags_and_joiners() {
        let text = "🧑🏽\u{200d}🚀🇵🇱🇯🇵e\u{301}❤\u{fe0f}中".repeat(2);
        // Each copy occupies 2 + 2 + 2 + 1 + 2 + 2 columns.
        for split in 0..=text.len() {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 32, 0)
                .with_grapheme_clustering(true);
            s.process_bytes(&text.as_bytes()[..split]);
            s.process_bytes(&text.as_bytes()[split..]);
            s.process_bytes(b"\x1b[6n");
            assert_eq!(s.drain_responses().concat(), b"\x1b[1;23R", "cut {split}");
            assert_eq!(s.export_text(0, 1), text, "cut {split}");
        }
    }

    #[test]
    fn mode_toggles_and_cluster_starts_match_scalar_delivery() {
        // Session replays toggle mode 2027 around single glyphs inside
        // large reads. Flags and symbol-block pictographs begin clusters
        // in the batched path, then VS16, ZWJ or a second indicator join.
        let mut input = b"\x1b[?2027h".to_vec();
        for i in 0..12 {
            input.extend(
                format!(
                    "job {i:02} 🇲🇽 👩\u{200d}⚕\u{fe0f} ❤\u{fe0f}\u{200d}🔥 ⚕x🇲🇽🇽\t\x1b[?2027l😀 \
                     \x1b[?2027h🏳\u{fe0f}\u{200d}🌈 ↔\u{301}⌚\x08✈\u{fe0f}\x1b[2b\x1b[3D\r\n"
                )
                .as_bytes(),
            );
        }
        for width in [1, 7, 23, 80] {
            let run = |n| {
                let mut screen =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, 4, width, 40);
                for bytes in input.chunks(n) {
                    screen.process_bytes(bytes);
                }
                (
                    screen.export_replay_bytes(),
                    screen.capture_frame(),
                    screen.text_lines(0, screen.total_text_lines()),
                )
            };
            let expected = run(1);
            for size in [15, 16, 63, 64, 128, 257, input.len()] {
                assert_eq!(run(size), expected, "read {size}, width {width}");
            }
        }
    }

    #[test]
    fn styled_runs_resume_normal_parsing_at_sequence_boundaries() {
        let mut bytes = b"long printable prefix \x1b[32mgreen\x1b[m normal\r\n".repeat(12);
        // A whole read takes the run path. A byte at a time goes through
        // vte, including private and extended forms with the same final byte.
        bytes.extend_from_slice(b"\x1b[?25l\x1b[?25$p\x1b[?25h\x1b[?25$p");
        bytes.extend_from_slice(b"\x1b[;5Habc\x1b[D\x1b[2X!\x1b[65537C\x1b[6n\x1b[;f");
        bytes.extend_from_slice(b"\x1b[2;3r\x1b[1;2;3r\x1b[?2H\x1b[4:1C\x1b[3 K\x1b[6n");
        bytes.extend_from_slice(b"\x1b[?2026h\x1b[31mred\x1b[m\x1b[6n\x1b[?2026l\x1b[38;2;");
        let run = |prefix: &[u8], size| {
            let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 20, 20);
            screen.process_bytes(prefix);
            for part in bytes.chunks(size) {
                screen.process_bytes(part);
            }
            screen.process_bytes(b"1;2;3m!\x1b[6n");
            (
                screen.export_replay_bytes(),
                screen.capture_frame(),
                screen.title(),
                screen.drain_responses(),
            )
        };
        for start in [b"".as_slice(), b"\x1b]2;", b"\x1bP$q", b"\x1b[?2026h"] {
            let expected = run(start, 1);
            for size in [16, 17, bytes.len()] {
                assert_eq!(run(start, size), expected, "read {size}");
            }
        }
    }

    #[test]
    fn synchronized_frames_consume_only_through_the_first_terminator() {
        let start = b"\x1b[?2026h";
        let end = b"\x1b[?2026l";
        for cut in 0..=end.len() {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 32, 20);
            s.process_bytes(b"\x1b[?2026hone\x1b[6n");
            s.process_bytes(&end[..cut]);
            if cut < end.len() {
                assert!(s.snapshot().trim().is_empty());
                assert!(s.drain_responses().is_empty());
            }
            let tail = [&end[cut..], start, b"two", end, start, b"three"].concat();
            s.process_bytes(&tail);
            assert_eq!(s.snapshot().trim(), "onetwo");
            assert_eq!(s.drain_responses(), [b"\x1b[1;4R"]);
            s.process_bytes(end);
            assert_eq!(s.snapshot().trim(), "onetwothree");
        }
    }

    #[test]
    fn links_preserve_unicode_and_sync_boundaries_across_reads() {
        let input = concat!(
            "\x1b]8;;https://one.test/\x07東京\x1b]8;;\x1b\\ ",
            "\x1b]8;id=a;https://two.test/a;b\x1b\\e\u{301}\x1b]8;;\x07",
            "\x1b[?2026hheld\x1b[6n",
        );
        let run = |split| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 24, 10);
            let (a, b) = input.as_bytes().split_at(split);
            s.process_bytes(a);
            s.process_bytes(b);
            let frame = s.render_snapshot();
            assert_eq!(frame.hyperlinks.len(), 2);
            assert_eq!(&*frame.hyperlinks[0].uri, "https://one.test/");
            assert_eq!(&*frame.hyperlinks[1].uri, "https://two.test/a;b");
            assert!(s.drain_responses().is_empty());
            s.process_bytes(b"\x1b[?2026l");
            (s.export_replay_bytes(), s.drain_responses())
        };
        let expected = run(0);
        for split in 1..input.len() {
            assert_eq!(run(split), expected, "split {split}");
        }
    }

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

    #[cfg(feature = "terminal-core-images")]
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

    #[cfg(feature = "terminal-core-images")]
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
        for cluster in [false, true] {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 20, 0)
                .with_grapheme_clustering(cluster);
            s.process_bytes(format!("a{}b", "\u{301}".repeat(8192)).as_bytes());
            assert_eq!(
                s.text_lines(0, 1),
                [format!("a{}b", "\u{301}".repeat(1024))]
            );
        }
    }

    /// A PTY may split an unfinished UTF-8 scalar or control string anywhere. Mix
    /// real commands with arbitrary bytes, then force a reply and reflow the result.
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
        // The first two seeds changed REP's operand on a fragmented C1 control.
        // On d08b2ea the other seven split an OSC from a following graphics APC.
        const REGRESSIONS: [u64; 9] = [
            810, 15_996, 55_260, 112_833, 328_953, 332_101, 520_463, 558_082, 977_487,
        ];
        for seed in (1..=count).chain(REGRESSIONS.into_iter().filter(|&seed| seed > count)) {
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
            let observe = |chunk, cut| {
                let mut screen = TerminalScreen::with_engine(
                    TerminalEngineKind::Native,
                    1 + ((seed / 5) % 6) as u16,
                    1 + (seed % 17) as u16,
                    20,
                );
                for part in data[..cut].chunks(chunk).chain(data[cut..].chunks(chunk)) {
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
            let whole = observe(usize::MAX, 0);
            assert_eq!(
                whole,
                observe(chunk, 0),
                "seed={seed} chunk={chunk} bytes={data:02x?}"
            );
            if REGRESSIONS.contains(&seed) {
                for cut in 1..data.len() {
                    assert_eq!(
                        whole,
                        observe(usize::MAX, cut),
                        "seed={seed} cut={cut} bytes={data:02x?}"
                    );
                }
            }
        }
    }

    #[test]
    fn synchronized_redraw_frames_preserve_ed2_history_and_chunk_invariance() {
        let mut input = Vec::new();
        for frame in 0..12usize {
            input.extend_from_slice(b"\x1b[?2026h\x1b[H\x1b[2J");
            // Mix styled trailing spaces, flags-only runs, unstyled gaps and queries.
            for row in 0..4usize {
                let color = (frame * 37 + row * 19) % 256;
                input.extend_from_slice(
                    format!(
                        "\x1b[{};1H\x1b[38;5;{color}mf{frame}r{row}  long colored status line  \x1b[0m \x1b[1mb\x1b[0m  ",
                        row + 1
                    )
                    .as_bytes(),
                );
            }
            if frame == 5 {
                // Non-ground / nested sync inside a frame followed immediately by another frame.
                input.extend_from_slice(b"\x1b[?2026h\x1b]2;mid\x07\x1b[6n");
            }
            input.extend_from_slice(b"\x1b[?2026l");
        }
        let run = |chunk| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 40, 30);
            for part in input.chunks(chunk) {
                s.process_bytes(part);
            }
            (
                s.capture_frame(),
                s.export_replay_bytes(),
                s.total_scrollback_rows(),
                s.scrollback_lineage(),
                s.title(),
                s.drain_responses(),
            )
        };
        let expected = run(1);
        assert_eq!(expected.2, 30);
        for chunk in [7, 15, 64, 257, input.len()] {
            assert_eq!(run(chunk), expected, "chunk {chunk}");
        }
    }

    #[test]
    fn indexed_fg_fast_path_matches_scalar_sgr_across_pen_states() {
        let input = concat!(
            "\x1b[38;5;0ma\x1b[38;5;007mb\x1b[38;5;255mc\x1b[38;5;256md\x1b[38;5;me",
            "\x1b[38;5;42;1mf\x1b[38;5;200mg\x1b[48;5;17m\x1b[38;5;99mh",
            "\x1b[0;58;5;202m\x1b[4m\x1b[38;5;120mi",
            "\x1b[0m\x1b]8;;https://example.test\x07\x1b[38;5;33mj\x1b]8;;\x07",
            "\x1b[0m\x1b[1\"q\x1b[38;5;77mk\x1b[0\"q\x1b[38;5;88ml\x1b[?2Km\r\n",
        );
        let run = |chunk| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 32, 4);
            for part in input.as_bytes().chunks(chunk) {
                s.process_bytes(part);
            }
            (s.capture_frame(), s.export_replay_bytes())
        };
        assert_eq!(run(input.len()), run(1));
    }
}
