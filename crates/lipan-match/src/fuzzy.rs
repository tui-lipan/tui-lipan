//! Linear subsequence matching with no per-candidate score matrix. Work on
//! borrowed bytes for ASCII, and on already folded characters for Unicode.

pub(super) trait Unit: Copy + Eq + Into<char> {
    fn basename(hay: &[Self]) -> usize {
        hay.iter()
            .rposition(|&c| matches!(c.into(), '/' | '\\'))
            .map_or(0, |i| i + 1)
    }
    fn folded(self, ignore_case: bool) -> Self;
    fn alphanumeric(self) -> bool {
        self.into().is_alphanumeric()
    }
    fn lower(self) -> bool {
        self.into().is_lowercase()
    }
    fn upper(self) -> bool {
        self.into().is_uppercase()
    }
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
    fn alphanumeric(self) -> bool {
        self.is_ascii_alphanumeric()
    }
    fn lower(self) -> bool {
        self.is_ascii_lowercase()
    }
    fn upper(self) -> bool {
        self.is_ascii_uppercase()
    }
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
        return long_substring(hay, needle, ignore_case, |_| true);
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
fn long_substring<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    mut accept: impl FnMut(usize) -> bool,
) -> Option<usize> {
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
            if accept(i + 1 - len) {
                return Some(i + 1 - len);
            }
            len = prefix[len - 1];
        }
    }
    None
}

fn word_start<T: Unit>(hay: &[T], i: usize, initials: &[u64]) -> bool {
    if i == 0
        || initials
            .get(i / 64)
            .is_some_and(|word| word & (1 << (i % 64)) != 0)
    {
        return true;
    }
    let prev = hay[i - 1];
    !prev.alphanumeric() || (prev.lower() && hay[i].upper())
}

/// Append sorted character offsets for a single term. Reject misses before
/// touching the output buffer, even for partial matches.
#[cfg(test)]
fn fuzzy<T: Unit>(hay: &[T], needle: &[T], ignore_case: bool, hits: &mut Vec<u32>) -> Option<u32> {
    scan(hay, needle, ignore_case, Some(hits)).map(|(score, _)| score)
}

#[inline]
fn first_span<T: Unit>(
    hay: &[T],
    first: T,
    rest: &[T],
    slack: usize,
    ignore_case: bool,
) -> Option<(usize, usize)> {
    let start = first.find(&hay[..=slack], ignore_case)?;
    let mut end = start + 1;
    for (i, &n) in rest.iter().enumerate() {
        // Leave at least one character for each remaining query character.
        if hay[end].folded(ignore_case) != n {
            end += 1 + n.find(&hay[end + 1..slack + i + 2], ignore_case)?;
        }
        end += 1;
    }

    Some((start, end))
}

/// Return the score and whether at least two characters matched in a run.
/// Standalone ranking can skip writing positions entirely.
#[inline]
pub(super) fn scan<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    hits: Option<&mut Vec<u32>>,
) -> Option<(u32, bool)> {
    scan_prepared(hay, needle, ignore_case, hits, None, &[])
}

/// The basename offset is one past the last slash, or zero without a slash.
/// Defer its computation until we know the term is present.
#[inline]
pub(super) fn scan_prepared<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    mut hits: Option<&mut Vec<u32>>,
    basename: Option<usize>,
    initials: &[u64],
) -> Option<(u32, bool)> {
    let (&first, rest) = needle.split_first()?;
    let slack = hay.len().checked_sub(needle.len())?;
    let (start, mut end) = first_span(hay, first, rest, slack, ignore_case)?;
    // Bound the extra work of path-aware ranking. Large log lines and
    // documents get ordinary word scoring without scanning for slashes.
    let basename = |from: usize| {
        if hay.len() > 1024 {
            0
        } else {
            basename.unwrap_or_else(|| from + T::basename(&hay[from..]))
        }
    };
    let count = u32::try_from(needle.len()).ok()?;
    // Keep length a tie-breaker within comparable alignments. Bucketing
    // limits the penalty for deeply nested paths and verbose descriptions.
    let compact = 6u32.saturating_sub((slack + 1).ilog2());
    let offset = end - needle.len();
    let run = if start == offset {
        Some(start)
    } else if hay[slack].folded(ignore_case) == first
        && word_start(hay, slack, initials)
        && hay[slack + 1..]
            .iter()
            .zip(rest)
            .all(|(&c, &n)| c.folded(ignore_case) == n)
    {
        // A whole-word suffix (often a file extension) beats a scattered
        // match and cannot be inside a parent directory.
        Some(slack)
    } else {
        substring(&hay[offset..], needle, ignore_case).map(|i| offset + i)
    };
    if let Some(i) = run {
        let (i, bonus) = if i == slack {
            // A suffix reaches the filename by definition.
            (i, run_quality(hay, i, hay.len(), 0, initials))
        } else {
            // All later runs end after this one, so only subsequent
            // separators can distinguish them from this occurrence.
            best_run(
                hay,
                needle,
                ignore_case,
                i,
                basename(i + needle.len()),
                initials,
            )
        };
        let last = u32::try_from(i + needle.len()).ok()?;
        if let Some(hits) = hits {
            hits.extend(last - count..last);
        }
        return Some((
            count.saturating_mul(30).saturating_add(bonus + compact),
            count >= 2,
        ));
    }

    // Work back from the earliest completion to close gaps. A second,
    // independent cursor lets each hit move right to a better initial
    // (e.g. "ss" in "System Settings") without losing earlier characters.
    let basename = basename(0);
    if start < basename
        && basename <= slack
        && let Some((_, local_end)) =
            first_span(&hay[basename..], first, rest, slack - basename, ignore_case)
    {
        end = basename + local_end;
    }
    let mut cursor = end;
    let mut next = hay.len();
    let mut score = 0u32;
    u32::try_from(hay.len()).ok()?;
    let base = hits.as_mut().map_or(0, |out| {
        out.reserve(needle.len());
        out.len()
    });
    for &n in needle.iter().rev() {
        cursor = hay[..cursor]
            .iter()
            .rposition(|&c| c.folded(ignore_case) == n)?;
        let mut i = cursor;
        // Bound alternate placements to a small neighbourhood even for
        // repeated letters and arbitrarily long log lines.
        if next > i + 1 && !word_start(hay, i, initials) {
            let limit = next.min(i + 24);
            let mut j = i + 1;
            while let Some(step) = n.find(&hay[j..limit], ignore_case) {
                j += step;
                if word_start(hay, j, initials) {
                    i = j;
                    break;
                }
                j += 1;
            }
        }
        let gap = if next == hay.len() { 0 } else { next - i - 1 };
        let bonus = if next != hay.len() && gap == 0 {
            12
        } else if word_start(hay, i, initials) {
            8
        } else {
            0
        };
        score = score.saturating_add(17 + bonus - gap.min(7) as u32);
        if let Some(out) = &mut hits {
            out.push(i as u32);
        }
        next = i;
    }
    if let Some(out) = hits {
        out[base..].reverse();
    }
    let position = if next >= basename {
        6 + 4u32.saturating_sub((next - basename) as u32)
    } else {
        0
    };
    Some((score.saturating_add(position + compact), false))
}

// Prefer whole words to prefixes and prefixes to interior substrings.
// A run reaching the filename beats one confined to a parent directory.
fn run_quality<T: Unit>(hay: &[T], i: usize, end: usize, basename: usize, initials: &[u64]) -> u32 {
    let path = 14 * u32::from(end >= basename);
    if !word_start(hay, i, initials) {
        return path;
    }
    let prefix = i == 0 || matches!(hay[i - 1].into(), '/' | '\\');
    let whole = end == hay.len() || !hay[end].alphanumeric() || word_start(hay, end, initials);
    path + 7 + 4 * u32::from(whole) + 2 * u32::from(prefix)
}

fn best_run<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    first: usize,
    basename: usize,
    initials: &[u64],
) -> (usize, u32) {
    let quality = |i: usize| run_quality(hay, i, i + needle.len(), basename, initials);
    let mut best = (first, quality(first));
    // A whole word in the filename is the highest remaining tier.
    const WHOLE_WORD: u32 = 14 + 7 + 4;
    if best.1 >= WHOLE_WORD {
        return best;
    }
    let offset = first + 1;
    let mut consider = |i: usize| {
        let bonus = quality(i);
        if bonus > best.1 {
            best = (i, bonus);
        }
        bonus >= WHOLE_WORD
    };
    if let [letter] = needle {
        let mut start = offset;
        let mut limit = hay.len();
        if offset < basename {
            // Search the filename first. A single letter may recur in many
            // directories, none of which can improve on a filename hit.
            if let Some(step) = letter.find(&hay[basename..], ignore_case) {
                if consider(basename + step) {
                    return best;
                }
                start = basename + step + 1;
            } else {
                limit = basename;
            }
        }
        while let Some(step) = letter.find(&hay[start..limit], ignore_case) {
            start += step;
            if consider(start) {
                break;
            }
            start += 1;
        }
    } else if needle.len() > 32 {
        long_substring(&hay[offset..], needle, ignore_case, |i| {
            consider(offset + i)
        });
    } else {
        let mut start = offset;
        while let Some(step) = substring(&hay[start..], needle, ignore_case) {
            start += step;
            if consider(start) {
                break;
            }
            start += 1;
        }
    }
    best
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
    fn score_and_highlights_choose_the_same_alignment() {
        for (text, query, expected) in [
            ("catalog log", "log", [8, 9, 10].as_slice()),
            ("app/apple/NewActivity", "a", &[13]),
            ("repo/src/lib.rs", "p", &[2]),
            ("part/pack/path", "/", &[9]),
            ("barbecue FooBar", "bar", &[12, 13, 14]),
            ("src/lib/src.rs", "src", &[8, 9, 10]),
            (r"test\unit\test.rs", "test", &[10, 11, 12, 13]),
            ("System Settings", "ss", &[0, 7]),
            ("fooBar Baz", "fb", &[0, 3]),
            ("FooBar/src/FooBar", "fb", &[11, 14]),
            ("aabb/bundle/aabb", "aabb", &[12, 13, 14, 15]),
        ] {
            let mut hits = vec![];
            let score = fuzzy(text.as_bytes(), query.as_bytes(), true, &mut hits).unwrap();
            assert_eq!(hits, expected, "{text}");
            let expected = Some((
                score,
                expected.len() > 1 && expected.windows(2).all(|p| p[0] + 1 == p[1]),
            ));
            let text = text.as_bytes();
            let query = query.as_bytes();
            assert_eq!(super::scan(text, query, true, None), expected);
            let base = <u8 as super::Unit>::basename(text);
            assert_eq!(
                super::scan_prepared(text, query, true, None, Some(base), &[]),
                expected
            );
        }
    }

    #[test]
    fn compact_labels_and_basename_matches_rank_above_distractors() {
        for (query, better, worse) in [
            ("src", "src", "src/lib.rs"),
            ("log", "Log file", "Log all incoming network connections"),
            ("log", "Open log", "Catalog"),
            ("bar", "FooBar", "foobar"),
            ("mod", "src/mod.rs", "mod/src/lib.rs"),
            ("fb", "src/FooBar", "FooBar/src/lib.rs"),
        ] {
            let score = |text: &str| {
                super::scan(text.as_bytes(), query.as_bytes(), true, None)
                    .unwrap()
                    .0
            };
            assert!(score(better) > score(worse), "{query}: {better} vs {worse}");
        }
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
