//! Bulk ingestion and synchronized output framing.
use super::super::stream::{MAX_OSC_BYTES, Params, Parser, Perform};
use super::{Dispatch, EngineObserver};

/// Longest escape sequence carried over to the next read.
pub(super) const STASH: usize = 64;
/// The shortest read for which the styled history batch pays its setup.
/// Shorter reads print their few records directly.
const MIN_BATCH_BYTES: usize = 256;
/// The shortest read considered for batching plain lines.
pub(super) const MIN_LINE_BATCH_BYTES: usize = 512;

#[derive(Default)]
pub(super) struct BoundedParser {
    vt: Parser,
    // A cut scalar or escape header still eligible for bulk processing.
    pub(super) stash: Vec<u8>,
}

// Check RIS and DECRST. Stop looking back at the previous final
// byte, even across a read boundary, so each byte is scanned at most once.
pub(super) fn sync_end(held: &[u8], input: &[u8]) -> Option<usize> {
    // A private reset needs '?' and RIS needs ESC c. Skip prose and
    // ordinary SGR runs in bulk instead of visiting every 'l' and 'c'.
    // A split reset may have its '?' in the previous read, so check the
    // prefix before the first fresh escape with the full scanner.
    if input.len() >= 128 {
        let start = if held.is_empty() {
            0
        } else {
            let at = memchr::memchr(0x1b, input).unwrap_or(input.len());
            if let Some(end) = scan_reset(held, &input[..at]) {
                return Some(end);
            }
            at
        };
        let rest = &input[start..];
        let private = memchr::memchr(b'?', rest).unwrap_or(rest.len());
        if let Some(at) = memchr::memmem::find(&rest[..private], b"\x1bc") {
            return Some(start + at + 2);
        }
        if private == rest.len() {
            return None;
        }
        // Keep ESC [ together with the common single-mode reset. A
        // combined or fragmented reset still needs the full dispatch.
        let offset = start + private.saturating_sub(2);
        return scan_reset(&input[start..offset], &input[offset..]).map(|end| offset + end);
    }
    scan_reset(held, input)
}

fn scan_reset(held: &[u8], input: &[u8]) -> Option<usize> {
    memchr::memchr2_iter(b'l', b'c', input)
        .find(|&at| {
            let previous = input[..at].last().or_else(|| held.last()).copied();
            if input[at] == b'c' {
                return previous == Some(0x1b);
            }
            // In ordinary prose most occurrences of l cannot finish a
            // private mode reset. Avoid searching for an introducer then.
            if !matches!(
                previous,
                Some(b'0'..=b'9' | b';' | b':' | 0..=0x1f | 0x7f..=0xff)
            ) {
                return false;
            }
            if input[..at].ends_with(b"\x1b[?2026") {
                return true;
            }
            let mut tail = held.iter().chain(&input[..at]).rev().copied().enumerate();
            if !matches!(
                tail.find(|&(_, b)| matches!(b, 0x1b | 0x40..=0x7e)),
                Some((_, b'['))
            ) {
                return false;
            }
            let Some((offset, 0x1b)) = tail.find(|&(_, b)| matches!(b, 0x1b | 0x20..=0x7e)) else {
                return false;
            };
            // Let the decoder handle combined resets, parameter overflow, subparameters
            // and cancellation exactly as in the actual control dispatch.
            let len = offset + 1;
            let mut parser = Parser::default();
            let mut reset = SyncReset(false);
            if len > at {
                parser.advance(&mut reset, &held[held.len() - (len - at)..]);
            }
            parser.advance(&mut reset, &input[at.saturating_sub(len)..=at]);
            reset.0
        })
        .map(|at| at + 1)
}

struct SyncReset(bool);

impl Perform for SyncReset {
    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.0 = !ignore && inter == b"?" && action == 'l' && params.iter().any(|p| p[0] == 2026);
    }
}

fn backspaces(bytes: &[u8]) -> usize {
    let mut n = 0;
    for &word in bytes.as_chunks::<8>().0 {
        let diff = u64::from_le_bytes(word) ^ u64::from_le_bytes([8; 8]);
        if diff != 0 {
            return n + diff.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    n + bytes[n..].iter().take_while(|&&b| b == 8).count()
}

// Scan complete words of ASCII in long runs. For each low seven-bit
// byte, adding 1 detects DEL, adding 96 detects the printable range.
// The high bit of the original byte excludes non-ASCII and any carry
// across lanes can only occur in a word we already have to reject.
#[inline]
fn ascii_prefix(bytes: &[u8]) -> usize {
    let mut i = 0;
    if bytes.len() >= 8 && (32..127).contains(&bytes[0]) {
        for &chunk in bytes.as_chunks::<8>().0 {
            let b = u64::from_le_bytes(chunk);
            let invalid =
                b | b.wrapping_add(0x0101010101010101) | !b.wrapping_add(0x6060606060606060);
            let mask = invalid & 0x8080808080808080;
            if mask != 0 {
                return i + (mask.trailing_zeros() / 8) as usize;
            }
            i += 8;
        }
    }
    i + bytes[i..]
        .iter()
        .take_while(|&&b| (32..127).contains(&b))
        .count()
}

/// Record the printable run length before each CR, LF or CRLF. Keep the whole
/// read on the normal parser path if it contains other controls, non-ASCII
/// bytes, or more line breaks than fit in the caller's scratch space.
#[inline]
pub(super) fn short_ascii<'a>(mut bytes: &[u8], runs: &'a mut [u16]) -> Option<&'a [u16]> {
    if !(1..MIN_LINE_BATCH_BYTES).contains(&bytes.len()) || bytes[0] == 0x1b {
        return None;
    }
    let mut count = 0;
    loop {
        let n = ascii_prefix(bytes);
        if n == bytes.len() {
            return Some(&runs[..count]);
        }
        bytes = match &bytes[n..] {
            [b'\r', b'\n', rest @ ..] | [b'\r' | b'\n', rest @ ..] => rest,
            _ => return None,
        };
        *runs.get_mut(count)? = n as u16;
        count += 1;
    }
}

/// A truncated UTF-8 scalar or a prefix of a ground control other than OSC.
pub(super) fn partial(bytes: &[u8]) -> bool {
    match bytes {
        [0xc2..=0xf4, ..] if bytes.len() <= 3 => {
            str::from_utf8(bytes).is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        }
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

/// Length of a prefix that the decoder consumes from Ground and leaves it in Ground:
/// a C0 control other than CAN, SUB or ESC, RIS, or a complete CSI with an
/// optional private marker, numeric parameters and a final byte, or a
/// bounded OSC ending in BEL or ST. Use the streaming parser otherwise.
/// Also flag plain SGR. A private marker counts as an intermediate
/// in the decoder, even on sequences ending in `m` (modifyOtherKeys).
#[inline]
fn ground_step(bytes: &[u8]) -> Option<(usize, bool)> {
    // DEL reaches the decoder's print callback, which can buffer it as ASCII.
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
            // Up to two intermediates (the decoder's limit), as in DECSCUSR `CSI 2 SP q`.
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

#[cfg(feature = "image-placeholders")]
impl super::NativeEngine {
    pub fn in_osc(&self) -> bool {
        self.parser.vt.in_osc()
    }
}

impl BoundedParser {
    pub(super) fn in_ground(&self) -> bool {
        self.vt.in_ground()
    }

    pub(super) fn resume(
        &mut self,
        p: &mut Dispatch<'_, impl EngineObserver>,
        input: &[u8],
    ) -> usize {
        // A malformed or C1-containing run has already been scanned for its
        // end. Decode it once to avoid rescanning long invalid tails.
        if self.in_ground() && input[0] >= 32 {
            let end = memchr::memchr(0x1b, input).unwrap_or(input.len());
            self.vt.advance(p, &input[..end]);
            end
        } else {
            self.vt.one(p, input)
        }
    }

    pub(super) fn advance(&mut self, p: &mut Dispatch<'_, impl EngineObserver>, input: &[u8]) {
        self.vt.advance(p, input);
    }

    // A cut scalar followed by another cut scalar is common on tiny
    // reads. Keep that suffix in the same buffer for the next read.
    fn printable_prefix(state: &mut super::State, buffer: &[u8]) -> Option<usize> {
        // A truncated scalar is common on tiny reads. Utf8Chunks returns
        // the validated prefix without a second UTF-8 pass.
        let chunk = buffer.utf8_chunks().next()?;
        let text = chunk.valid();
        if text.len() != buffer.len() && !partial(&buffer[text.len()..]) {
            return None;
        }
        if text.as_bytes().contains(&0xc2) && text.chars().any(char::is_control) {
            return None;
        }
        if !text.is_empty() {
            state.print_unicode(text);
        }
        Some(text.len())
    }

    // Return the end of plain SGR parameters, resuming after any
    // previously validated digits. Private markers and intermediates
    // belong to the full dispatcher.
    #[inline]
    fn sgr_end(bytes: &[u8], old: usize) -> usize {
        let mut end = old.max(2);
        while end < bytes.len() && (b'0'..=b';').contains(&bytes[end]) {
            end += 1;
        }
        end
    }

    // Consume a short read containing text and SGR. Leave any other
    // control for the dispatcher, which owns observers and replies.
    #[inline]
    pub(super) fn short_prefix<'a>(
        &mut self,
        state: &mut super::State,
        mut bytes: &'a [u8],
    ) -> &'a [u8] {
        let old = self.stash.len();
        if old > 0 {
            self.stash.extend_from_slice(bytes);
            if self.stash[0] >= 0xc2 {
                let end = bytes
                    .iter()
                    .position(|&b| b < 32 || b == 127)
                    .unwrap_or(bytes.len());
                let Some(n) = Self::printable_prefix(state, &self.stash[..old + end]) else {
                    self.stash.truncate(old);
                    return bytes;
                };
                if end == bytes.len() {
                    self.stash.copy_within(n.., 0);
                    self.stash.truncate(old + end - n);
                    return &[];
                }
                // A control broke the scalar. Let the decoder recover it.
                if n == 0 {
                    self.stash.truncate(old);
                    return bytes;
                }
                self.stash.clear();
                bytes = &bytes[n - old..];
            } else {
                if !self.stash.starts_with(b"\x1b[")
                    || (old > 2 && (self.stash[2] > b';' || self.stash[old - 1] < b'0'))
                {
                    self.stash.truncate(old);
                    return bytes;
                }
                let end = Self::sgr_end(&self.stash, old);
                if end == self.stash.len() && end <= STASH {
                    return &[];
                }
                if self.stash.get(end) != Some(&b'm') {
                    self.stash.truncate(old);
                    return bytes;
                }
                state.apply_sgr(&self.stash[2..end]);
                self.stash.clear();
                bytes = &bytes[end + 1 - old..];
            }
        }
        while !bytes.is_empty() {
            if bytes[0] == 0x1b {
                if bytes.len() == 1 {
                    self.stash.push(0x1b);
                    return &[];
                }
                if bytes[1] != b'[' {
                    break;
                }
                let end = Self::sgr_end(bytes, 2);
                if end == bytes.len() {
                    self.stash.extend_from_slice(bytes);
                    return &[];
                }
                if bytes[end] != b'm' {
                    break;
                }
                state.apply_sgr(&bytes[2..end]);
                bytes = &bytes[end + 1..];
            } else if let Some(tail) = bytes.strip_prefix(b"\r\n") {
                state.carriage_return();
                state.index(true);
                bytes = tail;
            } else {
                let n = ascii_prefix(bytes);
                if bytes.get(n).is_some_and(|b| !b.is_ascii()) {
                    let end = bytes[n..]
                        .iter()
                        .position(|&b| b < 32 || b == 127)
                        .map_or(bytes.len(), |i| n + i);
                    if let Some(valid) = Self::printable_prefix(state, &bytes[..end]) {
                        if end == bytes.len() {
                            self.stash.extend_from_slice(&bytes[valid..]);
                            return &[];
                        }
                        bytes = &bytes[valid..];
                        if valid == end {
                            continue;
                        }
                    }
                    break;
                }
                if n == 0 {
                    break;
                }
                state.print_ascii(&bytes[..n]);
                bytes = &bytes[n..];
            }
        }
        bytes
    }

    // Keep a split scalar with the printable bytes following it. This
    // gives the cluster logic the same context as an uninterrupted read.
    fn join_scalar<'b, O: EngineObserver>(
        &mut self,
        d: &mut Dispatch<'_, O>,
        bytes: &'b [u8],
    ) -> &'b [u8] {
        let old = self.stash.len();
        let prefix = &bytes[..bytes.len().min(STASH)];
        let take = prefix
            .iter()
            .position(|&b| b < 32 || b == 127)
            .unwrap_or(prefix.len());
        self.stash.extend_from_slice(&bytes[..take]);
        let valid = match str::from_utf8(&self.stash) {
            Ok(text) => Some(text),
            Err(e) if e.valid_up_to() != 0 => str::from_utf8(&self.stash[..e.valid_up_to()]).ok(),
            Err(e) if e.error_len().is_none() && take == bytes.len() => return &[],
            _ => None,
        };
        if let Some(text) = valid
            && !(text.as_bytes().contains(&0xc2) && text.chars().any(char::is_control))
        {
            d.state.print_unicode(text);
            let consumed = text.len() - old;
            self.stash.clear();
            return &bytes[consumed..];
        }
        // Keep the decoder's cancellation and malformed-input behavior.
        let mut prefix = std::mem::take(&mut self.stash);
        self.vt.advance_until_terminated(d, &prefix[..old]);
        prefix.clear();
        self.stash = prefix;
        bytes
    }

    /// Complete a scalar or escape sequence cut by the previous read and
    /// return the rest of `bytes`. The decoder never saw the stash, so it is still
    /// in Ground. Reuse its capacity across fragmented escape sequences.
    #[inline]
    pub(super) fn join_stash<'b, O: EngineObserver>(
        &mut self,
        d: &mut Dispatch<'_, O>,
        bytes: &'b [u8],
    ) -> &'b [u8] {
        let old = self.stash.len();
        if self.stash[0] >= 0xc2 {
            return self.join_scalar(d, bytes);
        }
        self.stash
            .extend_from_slice(&bytes[..bytes.len().min(STASH)]);
        let step = ground_step(&self.stash);
        if !d.state.sync && step.is_none() && self.stash.len() <= STASH && partial(&self.stash) {
            return &[];
        }
        let mut joined = std::mem::take(&mut self.stash);
        let rest = if !d.state.sync
            && let Some((len, _)) = step
        {
            let tail = self.ingest_runs(d, &joined[..len]);
            debug_assert!(tail.is_empty());
            &bytes[len - old..]
        } else {
            // Hand the original bytes to the decoder in order, as before stashing.
            let read = self.vt.advance_until_terminated(d, &joined[..old]);
            debug_assert_eq!(read, old);
            bytes
        };
        joined.clear();
        self.stash = joined;
        rest
    }

    // Start and finish in Ground. Deliver printable runs directly instead
    // of dispatching one callback per scalar. Bypass the decoder only for complete
    // sequences that return the parser to Ground.
    pub(super) fn ingest_runs<'a>(
        &mut self,
        p: &mut Dispatch<'_, impl EngineObserver>,
        mut bytes: &'a [u8],
    ) -> &'a [u8] {
        // Finish text buffered by the decoder before handling any complete runs.
        p.print_pending();
        // When applying a held frame, mode 2026 must still be set for
        // queries. Only a *new* frame should stop normal input processing.
        let stop_at_sync = !p.state.sync;
        // Bytes and logical row number at the start of a printable
        // record on a freshly scrolled bottom row.
        let mut line: Option<(&[u8], usize)> = None;
        // Whether the record before the next CRLF printed Unicode. The
        // next one most likely does too, so skip the styled batch then.
        let mut unicode = false;
        let batch = bytes.len() >= MIN_BATCH_BYTES;
        while !bytes.is_empty() {
            if bytes.first() != Some(&0x1b) {
                let count = ascii_prefix(bytes);
                if bytes.get(count).is_some_and(|b| !b.is_ascii()) {
                    let end = bytes[count..]
                        .iter()
                        .position(|&b| b < 32 || b == 127)
                        .map_or(bytes.len(), |pos| count + pos);
                    // Keep the printable prefix of a truncated read. Hand
                    // the entire remaining tail to the decoder once, even on an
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
                    // C1 controls must reach the decoder's execute callback.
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
            if bytes.is_empty() {
                break;
            }
            if let Some(next) = bytes.strip_prefix(b"\r\n") {
                let mut rest = next;
                if let Some((start, row)) = line {
                    let record = &start[..start.len() - next.len()];
                    if record.len() >= 32 && next.starts_with(record) {
                        rest = p.state.repeat_record(record, next, row);
                    }
                }
                p.state.carriage_return();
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
            } else if bytes[0] == 8 {
                // Readline moves back a word one column at a time.
                // No cells or observer events change between moves.
                let count = backspaces(bytes);
                p.state.width_recovery = None;
                p.print_pending();
                p.state.dcs.cancel_pending();
                let grid = &mut p.state.screen.grid;
                grid.x = grid.x.saturating_sub(count);
                grid.pending_wrap = false;
                bytes = &bytes[count..];
                line = None;
            } else if let Some(rest) = bytes
                .strip_prefix(b"\x1b[m")
                .or_else(|| bytes.strip_prefix(b"\x1b[0m"))
            {
                p.state.apply_sgr(&[]);
                bytes = rest;
            } else if bytes.get(3..7) == Some(b"8;2;")
                && let Some(rest) = p.state.rgb_run(bytes)
            {
                bytes = rest;
            } else if let Some((len, plain_sgr)) = ground_step(bytes) {
                if plain_sgr {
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
                    p.state.width_recovery = None;
                    p.state.sync = bytes[7] == b'h';
                    bytes = &bytes[8..];
                    if stop_at_sync && p.state.sync {
                        return bytes;
                    }
                    continue;
                }
                // Short C0 and ESC sequences have already been validated
                // by ground_step. Call the same handlers as the decoder directly.
                match &bytes[..len] {
                    [byte] => p.execute(*byte),
                    [0x1b, final_byte] => p.esc_dispatch(&[], false, *final_byte),
                    [0x1b, b' '..=b'/', final_byte] => {
                        p.esc_dispatch(&bytes[1..2], false, *final_byte)
                    }
                    seq if p.edit_csi(seq) => {}
                    seq => self.vt.advance(p, seq),
                }
                bytes = &bytes[len..];
                if stop_at_sync && p.state.sync {
                    return bytes;
                }
            } else {
                return bytes;
            }
        }
        bytes
    }
}
