//! Try one edit in a contiguous span only after ordinary subsequence search
//! failed. A missing query letter is already a subsequence of the field.

use crate::fuzzy::Unit;

pub(super) const LENGTHS: std::ops::RangeInclusive<usize> = 4..=64;

// The term length cap bounds work per candidate regardless of the input.
// No matrix or per-window allocation is needed: the first mismatch must be
// the edit (or one of several equivalent edits within a run of repeats).
pub(super) fn find<T: Unit>(
    hay: &[T],
    needle: &[T],
    ignore_case: bool,
    hits: &mut Vec<u32>,
) -> Option<u32> {
    let len = needle.len();
    debug_assert!(LENGTHS.contains(&len));
    let equals = |a: &[T], b: &[T]| a.iter().zip(b).all(|(&x, &y)| x.folded(ignore_case) == y);
    for start in 0..=hay.len().checked_sub(len - 1)? {
        let field = &hay[start..];
        let mismatch = field
            .iter()
            .zip(needle)
            .take(len - 1)
            .take_while(|&(&x, &y)| x.folded(ignore_case) == y)
            .count();
        let replacement =
            field.len() >= len && equals(&field[mismatch + 1..], &needle[mismatch + 1..]);
        let swap = field.len() >= len
            && mismatch + 1 < len
            && field[mismatch].folded(ignore_case) == needle[mismatch + 1]
            && field[mismatch + 1].folded(ignore_case) == needle[mismatch]
            && equals(&field[mismatch + 2..], &needle[mismatch + 2..]);
        let (start, width) = if replacement
            && field[mismatch].into().is_whitespace()
            && (mismatch == 0 || mismatch + 1 == len)
        {
            // Dropping an extra query letter at a word edge is just as
            // accurate as substituting the space and keeps it unhighlighted.
            (start + usize::from(mismatch == 0), len - 1)
        } else if replacement || swap {
            (start, len)
        } else if equals(&field[mismatch..], &needle[mismatch + 1..]) {
            // The query has an extra letter.
            (start, len - 1)
        } else {
            continue;
        };
        hits.extend(u32::try_from(start).ok()?..u32::try_from(start + width).ok()?);
        // Even a contiguous-run bonus must leave these below a sparse hit.
        return Some(4 * len as u32);
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::{CaseMatching, MatchMode, Matcher, Normalization};

    fn fuzzy(query: &str) -> Matcher {
        Matcher::new(
            query,
            MatchMode::Fuzzy,
            CaseMatching::Smart,
            Normalization::Smart,
        )
    }

    #[test]
    fn one_edit_is_opt_in_and_highlights_the_original_span() {
        let mut hits = vec![];
        for query in ["serach", "searrch", "seurch", "séarch", "xearch", "searchx"] {
            assert!(fuzzy(query).indices("Search", &mut hits).is_none());
            let mut matcher = fuzzy(query).typo_tolerance(true);
            let score = matcher.indices("Search", &mut hits).unwrap();
            assert_eq!(hits, [0, 1, 2, 3, 4, 5], "{query}");
            assert_eq!(matcher.score("Search", &mut hits), Some((score, true)));
        }
        let mut matcher = fuzzy("serach").typo_tolerance(true);
        assert!(matcher.indices("猫 search", &mut hits).is_some());
        assert_eq!(hits, [2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn extra_letters_at_word_edges_do_not_highlight_adjacent_spaces() {
        let mut hits = vec![];
        for query in ["xsearch", "searchx"] {
            let mut matcher = fuzzy(query).typo_tolerance(true);
            for text in ["foo Search bar", "foo\u{2003}Search\tbar"] {
                assert!(matcher.indices(text, &mut hits).is_some());
                assert_eq!(hits, [4, 5, 6, 7, 8, 9], "{query} in {text}");
            }
        }
    }

    #[test]
    fn normal_matches_win_including_a_missing_query_letter() {
        let mut hits = vec![];
        let mut matcher = fuzzy("srch").typo_tolerance(true);
        let normal = matcher.indices("such search", &mut hits).unwrap();
        assert_eq!(hits, [5, 8, 9, 10]);
        let typo = matcher.indices("such", &mut hits).unwrap();
        assert!(normal > typo);
        let mut matcher = fuzzy("serch").typo_tolerance(true);
        assert!(matcher.indices("search", &mut hits).is_some());
        assert_eq!(hits, [0, 1, 3, 4, 5]);
    }

    #[test]
    fn tolerance_is_limited_to_one_edit_in_positive_fuzzy_terms() {
        for query in [
            "cat",
            "seruch",
            "'serach",
            "^serach",
            "serach$",
            "serach !search",
        ] {
            let mut matcher = Matcher::explorer(query).typo_tolerance(true);
            assert!(matcher.indices("search", &mut vec![]).is_none(), "{query}");
        }
        let mut matcher = Matcher::explorer("serach !serach").typo_tolerance(true);
        assert!(matcher.indices("search", &mut vec![]).is_some());
        assert!(
            fuzzy("dog")
                .typo_tolerance(true)
                .indices("dig", &mut vec![])
                .is_none()
        );
        assert!(
            fuzzy("serach")
                .typo_tolerance(true)
                .typo_tolerance(false)
                .indices("search", &mut vec![])
                .is_none()
        );
    }
}
