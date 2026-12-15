//! Linear subsequence matching with no per-candidate score matrix. Work on
//! borrowed bytes for ASCII, and on already folded characters for Unicode.

pub(super) trait Unit: Copy + Eq + Into<char> {
    fn folded(self, ignore_case: bool) -> Self;
    fn find(self, hay: &[Self], ignore_case: bool) -> Option<usize>;
}

impl Unit for char {
    fn folded(self, _: bool) -> Self {
        self
    }

    fn find(self, hay: &[Self], _: bool) -> Option<usize> {
        hay.iter().position(|&c| c == self)
    }
}

impl Unit for u8 {
    fn folded(self, ignore_case: bool) -> Self {
        if ignore_case {
            self.to_ascii_lowercase()
        } else {
            self
        }
    }

    #[inline]
    fn find(self, hay: &[Self], ignore_case: bool) -> Option<usize> {
        // Only fold when looking for letters. Applying the same bit to
        // punctuation would e.g. make '@' match '`'.
        let mask = if ignore_case && self.is_ascii_lowercase() {
            0x20
        } else {
            0
        };
        // A non-short-circuiting reduction over a fixed block lets LLVM
        // vectorize the search. Only the first matching block (or the final
        // tail) needs a precise position. Keep short labels on the fast path.
        let mut skipped = 0;
        if hay.len() >= 64 {
            for block in hay.as_chunks::<64>().0 {
                if block.iter().fold(false, |any, &c| any | (c | mask == self)) {
                    break;
                }
                skipped += 64;
            }
        }
        let (blocks, tail) = hay[skipped..].as_chunks::<8>();
        const ONES: u64 = 0x0101_0101_0101_0101;
        for (i, &block) in blocks.iter().enumerate() {
            let word = u64::from_le_bytes(block) | (ONES * u64::from(mask));
            let x = word ^ (ONES * u64::from(self));
            // A zero byte borrows from its neighbour, leaving the high bit
            // set. A borrow may affect later lanes but never the first hit.
            let zero = x.wrapping_sub(ONES) & !x & (ONES << 7);
            if zero != 0 {
                return Some(skipped + i * 8 + zero.trailing_zeros() as usize / 8);
            }
        }
        tail.iter()
            .position(|&c| c | mask == self)
            .map(|i| skipped + blocks.len() * 8 + i)
    }
}

/// Find the first contiguous run. The query has already been case folded
/// when required. For short terms, skip from one possible start to the next.
pub(super) fn substring<T: Unit>(hay: &[T], needle: &[T], ignore_case: bool) -> Option<usize> {
    let Some((&first, rest)) = needle.split_first() else {
        return Some(0);
    };
    let last = hay.len().checked_sub(needle.len())?;
    if needle.len() > 32 {
        return long_substring(hay, needle, ignore_case);
    }
    let mut start = 0;
    while start <= last {
        start += first.find(&hay[start..=last], ignore_case)?;
        if rest
            .iter()
            .zip(&hay[start + 1..])
            .all(|(&n, &c)| c.folded(ignore_case) == n)
        {
            return Some(start);
        }
        start += 1;
    }
    None
}

// Use Knuth-Morris-Pratt for long terms so a log line full of repeated
// prefixes can't cause a quadratic scan.
fn long_substring<T: Unit>(hay: &[T], needle: &[T], ignore_case: bool) -> Option<usize> {
    let mut prefix = vec![0; needle.len()];
    let mut len = 0;
    for i in 1..needle.len() {
        while len > 0 && needle[i] != needle[len] {
            len = prefix[len - 1];
        }
        len += usize::from(needle[i] == needle[len]);
        prefix[i] = len;
    }
    len = 0;
    for (i, &c) in hay.iter().enumerate() {
        let c = c.folded(ignore_case);
        while len > 0 && c != needle[len] {
            len = prefix[len - 1];
        }
        len += usize::from(c == needle[len]);
        if len == needle.len() {
            return Some(i + 1 - len);
        }
    }
    None
}

fn word_start<T: Unit>(hay: &[T], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = hay[i - 1].into();
    !prev.is_alphanumeric() || (prev.is_lowercase() && hay[i].into().is_uppercase())
}

/// Append sorted character offsets for a single term. Reject misses before
/// touching the output buffer, even for partial matches.
pub(super) fn fuzzy<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    hits: &mut Vec<u32>,
) -> Option<u32> {
    scan(hay, needle, ignore_case, Some(hits)).map(|(score, _)| score)
}

/// Return the score and whether at least two characters matched in a run.
/// Standalone ranking can skip writing positions entirely.
#[inline]
pub(super) fn scan<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    mut hits: Option<&mut Vec<u32>>,
) -> Option<(u32, bool)> {
    let (&first, rest) = needle.split_first()?;
    let slack = hay.len().checked_sub(needle.len())?;
    let start = first.find(&hay[..=slack], ignore_case)?;
    let mut end = start + 1;
    for (i, &n) in rest.iter().enumerate() {
        // Leave at least one character for each remaining query character.
        end += 1 + n.find(&hay[end..=slack + i + 1], ignore_case)?;
    }

    // No contiguous run can end before the earliest subsequence. Check
    // from that point onward, so "a-b-c abc" highlights the literal "abc".
    let run = if end - start == needle.len() {
        Some(start)
    } else {
        let offset = end - needle.len();
        substring(&hay[offset..], needle, ignore_case).map(|i| offset + i)
    };
    let count = u32::try_from(needle.len()).ok()?;
    if let Some(i) = run {
        let bonus = if hay.len() == needle.len() {
            6
        } else if i == 0 {
            5
        } else if word_start(hay, i) {
            3
        } else {
            0
        };
        if let Some(hits) = hits {
            hits.extend(u32::try_from(i).ok()?..u32::try_from(i + needle.len()).ok()?);
        }
        return Some((count.saturating_mul(30).saturating_add(bonus), count >= 2));
    }

    // Walk backward from the first completion to close gaps. This gives
    // compact highlights without storing the paths through a score matrix.
    let mut next = u32::try_from(end).ok()?;
    let mut score = 0u32;
    let base = hits.as_mut().map_or(0, |out| {
        out.reserve(needle.len());
        out.len()
    });
    for &n in needle.iter().rev() {
        let i = hay[..next as usize]
            .iter()
            .rposition(|&c| c.folded(ignore_case) == n)? as u32;
        let gap = next - i - 1;
        let bonus = if next as usize != end && gap == 0 {
            12
        } else if word_start(hay, i as usize) {
            8
        } else {
            0
        };
        score = score.saturating_add(17 + bonus - gap.min(8));
        if let Some(out) = &mut hits {
            out.push(i);
        }
        next = i;
    }
    if let Some(out) = hits {
        out[base..].reverse();
    }
    Some((score.saturating_add(4u32.saturating_sub(next)), false))
}

#[cfg(test)]
mod tests {
    use super::{fuzzy, substring};

    #[test]
    fn ascii_case_folding_preserves_punctuation_across_block_boundaries() {
        for offset in 0..151 {
            let mut line = [b'@'; 151];
            line[offset] = b'`';
            assert_eq!(substring(&line, b"`", true), Some(offset));
            line[offset] = b'A';
            assert_eq!(substring(&line, b"a", true), Some(offset));
            assert_eq!(substring(&line, b"a", false), None);
        }
    }

    #[test]
    fn literal_runs_win_even_after_a_complete_subsequence() {
        let mut hits = vec![1];
        let run = fuzzy(b"a-b-c ABC", b"abc", true, &mut hits).unwrap();
        assert_eq!(hits, [1, 6, 7, 8]);
        let scattered = fuzzy(b"a-b-c ABC", b"abc", false, &mut hits).unwrap();
        assert_eq!(hits, [1, 6, 7, 8, 0, 2, 4]);
        assert!(run > scattered);
        assert!(fuzzy(b"a-b-c", b"abcc", true, &mut hits).is_none());
        assert_eq!(hits, [1, 6, 7, 8, 0, 2, 4]);
    }

    #[test]
    fn prefer_initials_and_close_gaps() {
        let score = |s: &[u8]| fuzzy(s, b"fb", true, &mut Vec::new()).unwrap();
        assert!(score(b"FooBar") > score(b"foobar"));
        assert!(score(b"foo bar") > score(b"foo_far_away_baz"));
        let mut hits = Vec::new();
        fuzzy(&['α', 'β', 'α', 'δ', 'γ'], &['α', 'γ'], false, &mut hits).unwrap();
        assert_eq!(hits, [2, 4]);
    }

    #[test]
    fn long_repeated_prefixes_match_at_the_right_offset() {
        let mut hay = vec![b'A'; 100_000];
        hay.push(b'B');
        let mut needle = vec![b'a'; 500];
        needle.push(b'b');
        assert_eq!(substring(&hay, &needle, true), Some(99_500));
        assert_eq!(substring(&hay, &needle, false), None);
    }
}
