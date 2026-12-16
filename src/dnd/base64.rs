//! Base64 as the drag-and-drop protocol uses it: padding optional, streams split anywhere.
//!
//! A sender encodes each message on its own, and may split the encoding across escape codes at
//! any byte. [`Decoder`] carries a partial group from one escape code to the next and is finished
//! at the end of each message, where an unpadded tail is complete. [`StreamEncoder`] produces the
//! opposite: only whole three-byte groups until the stream ends, so a receiver that decodes the
//! whole stream as one encoding reads it correctly too.

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Base64 that could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid base64 in drag-and-drop payload")]
pub struct InvalidBase64;

/// Append the unpadded encoding of `bytes`.
pub(crate) fn encode_into(bytes: &[u8], out: &mut Vec<u8>) {
    let start = out.len();
    out.resize(start + bytes.len().div_ceil(3) * 4, 0);
    let written = STANDARD_NO_PAD
        .encode_slice(bytes, &mut out[start..])
        .expect("buffer sized for the encoding");
    out.truncate(start + written);
}

/// Decodes one message's base64 as its escape codes arrive.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    pending: [u8; 4],
    used: usize,
}

impl Decoder {
    /// Decode what `input` completes, keeping a partial group for the next call.
    pub fn push(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Result<(), InvalidBase64> {
        // Complete the previous escape code's group before decoding aligned runs.
        while self.used != 0 && !input.is_empty() {
            self.feed(input[0], out)?;
            input = &input[1..];
        }

        // Bound speculative output space even for a long malformed message.
        // On whitespace, internal padding or invalid input replay that block
        // group by group to preserve both the decoded prefix and error timing.
        while input.len() >= 8 {
            let count = input.len().min(4096) / 4 * 4;
            let start = out.len();
            out.resize(start + count / 4 * 3, 0);
            match LENIENT.decode_slice(&input[..count], &mut out[start..]) {
                Ok(written) => out.truncate(start + written),
                Err(_) => {
                    out.truncate(start);
                    break;
                }
            }
            input = &input[count..];
        }
        for &byte in input {
            self.feed(byte, out)?;
        }
        Ok(())
    }

    fn feed(&mut self, byte: u8, out: &mut Vec<u8>) -> Result<(), InvalidBase64> {
        if matches!(byte, b'\r' | b'\n' | b' ' | b'\t') {
            return Ok(());
        }
        self.pending[self.used] = byte;
        self.used += 1;
        if self.used == self.pending.len() {
            self.flush_group(out)?;
        }
        Ok(())
    }

    /// End the message: decode a trailing unpadded group.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), InvalidBase64> {
        self.flush_group(out)
    }

    fn flush_group(&mut self, out: &mut Vec<u8>) -> Result<(), InvalidBase64> {
        let group = &self.pending[..std::mem::take(&mut self.used)];
        if group.len() == 1 {
            return Err(InvalidBase64);
        }
        // A sender may use an entire group of padding at a message boundary.
        if group.iter().all(|&b| b == b'=') {
            return Ok(());
        }
        let mut buffer = [0u8; 3];
        let written = LENIENT
            .decode_slice(group, &mut buffer)
            .map_err(|_| InvalidBase64)?;
        out.extend_from_slice(&buffer[..written]);
        Ok(())
    }
}

/// Decode a whole message's payload.
#[cfg(test)]
pub fn decode(input: &[u8]) -> Result<Vec<u8>, InvalidBase64> {
    let mut decoder = Decoder::default();
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    decoder.push(input, &mut out)?;
    decoder.finish(&mut out)?;
    Ok(out)
}

/// Holds back a partial three-byte group until more data or the end of the stream arrives.
#[derive(Clone, Debug, Default)]
pub struct StreamEncoder {
    carry: [u8; 3],
    used: usize,
}

impl StreamEncoder {
    /// Finish a partial group inline and borrow all other complete groups.
    pub fn push<'a>(&mut self, mut bytes: &'a [u8]) -> (Option<[u8; 3]>, &'a [u8]) {
        let first = if self.used > 0 {
            let count = bytes.len().min(3 - self.used);
            self.carry[self.used..self.used + count].copy_from_slice(&bytes[..count]);
            self.used += count;
            if self.used < 3 {
                return (None, &[]);
            }
            bytes = &bytes[count..];
            Some(self.carry)
        } else {
            None
        };
        let (whole, tail) = bytes.split_at(bytes.len() / 3 * 3);
        self.used = tail.len();
        self.carry[..self.used].copy_from_slice(tail);
        (first, whole)
    }

    /// Everything still held back.
    pub fn finish(&mut self) -> &[u8] {
        &self.carry[..std::mem::take(&mut self.used)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_split_at_every_byte_with_or_without_padding() {
        for data in [&b""[..], b"a", b"ab", b"abc", b"abcd", b"hello, world"] {
            for padded in [false, true] {
                let encoded = if padded {
                    base64::engine::general_purpose::STANDARD.encode(data)
                } else {
                    STANDARD_NO_PAD.encode(data)
                };
                for split in 0..=encoded.len() {
                    let mut decoder = Decoder::default();
                    let mut out = Vec::new();
                    decoder
                        .push(&encoded.as_bytes()[..split], &mut out)
                        .unwrap();
                    decoder
                        .push(&encoded.as_bytes()[split..], &mut out)
                        .unwrap();
                    decoder.finish(&mut out).unwrap();
                    assert_eq!(out, data, "{encoded:?} split at {split}");
                }
            }
        }
    }

    #[test]
    fn whitespace_and_padding_between_groups_preserve_the_stream() {
        let input = b"QUJDRA==\r\n==== R\tUZHSA= ";
        for step in 1..=input.len() {
            let mut decoder = Decoder::default();
            let mut out = vec![b'!'];
            for chunk in input.chunks(step) {
                decoder.push(chunk, &mut out).unwrap();
            }
            decoder.finish(&mut out).unwrap();
            assert_eq!(out, b"!ABCDEFGH", "step {step}");
        }
    }

    #[test]
    fn malformed_bulk_data_keeps_complete_groups_and_discards_the_bad_group() {
        let mut decoder = Decoder::default();
        let mut out = b"prefix".to_vec();
        let mut input = b"QUJD".repeat(1025);
        input.extend_from_slice(b"Q=JDQUJD");
        assert_eq!(decoder.push(&input, &mut out), Err(InvalidBase64));
        assert_eq!(&out[..6], b"prefix");
        assert_eq!(out[6..], b"ABC".repeat(1025));
        decoder.push(b"RP", &mut out).unwrap();
        decoder.finish(&mut out).unwrap();
        assert_eq!(out.last(), Some(&b'D')); // The wire accepts nonzero trailing bits.
    }

    #[test]
    fn refuses_a_lone_character_and_garbage() {
        assert_eq!(decode(b"QUJD="), Err(InvalidBase64));
        assert_eq!(decode(b"Q"), Err(InvalidBase64));
        assert_eq!(decode(b"QU!D"), Err(InvalidBase64));
        assert_eq!(decode(b"Q=JD"), Err(InvalidBase64));
    }

    #[test]
    fn the_stream_encoder_emits_whole_groups_until_the_end() {
        let mut encoder = StreamEncoder::default();
        assert_eq!(encoder.push(b"ab"), (None, &[][..]));
        assert_eq!(encoder.push(b"cde"), (Some(*b"abc"), &[][..]));
        assert_eq!(encoder.push(b"fxyz"), (Some(*b"def"), &b"xyz"[..]));
        assert_eq!(encoder.push(b"g"), (None, &[][..]));
        assert_eq!(encoder.finish(), b"g");
    }
}
