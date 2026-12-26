//! Converts between byte offsets and LSP positions, which count UTF-16 units.

use serde_json::{Value, json};
use std::ops::Range;

/// Returns `None` for a malformed position. One past the end of a line or of
/// the document moves back to that end, as the protocol asks.
pub fn offset(text: &str, position: &Value) -> Option<usize> {
    let line = position["line"].as_u64()?;
    let character = position["character"].as_u64()?;
    let mut start = 0;
    for _ in 0..line {
        match next_line(text, start) {
            Some(next) => start = next,
            None => return Some(text.len()),
        }
    }
    let mut units = 0;
    for (at, c) in text[start..].char_indices() {
        units += c.len_utf16() as u64;
        if units > character || c == '\n' || c == '\r' {
            return Some(start + at);
        }
    }
    Some(text.len())
}

pub fn range(text: &str, range: &Range<usize>) -> Value {
    json!({ "start": position(text, range.start), "end": position(text, range.end) })
}

fn position(text: &str, offset: usize) -> Value {
    let (mut line, mut start) = (0, 0);
    while let Some(next) = next_line(text, start).filter(|next| *next <= offset) {
        line += 1;
        start = next;
    }
    let character: usize = text[start..offset].chars().map(char::len_utf16).sum();
    json!({ "line": line, "character": character })
}

/// The start of the line after the one at `start`. Lines end in `\n`, `\r\n` or `\r`.
fn next_line(text: &str, start: usize) -> Option<usize> {
    let end = start + text[start..].find(['\n', '\r'])?;
    let length = if text[end..].starts_with("\r\n") {
        2
    } else {
        1
    };
    Some(end + length)
}
