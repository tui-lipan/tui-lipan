//! Shared line and word comparison. Tokens borrow the source so equality
//! includes line endings and byte offsets never split a UTF-8 character.

use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Equal,
    Delete,
    Insert,
}

pub(super) fn lines(mut text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    while let Some(end) = text.find(['\r', '\n']) {
        let len = if text[end..].starts_with("\r\n") {
            2
        } else {
            1
        };
        let (line, rest) = text.split_at(end + len);
        result.push(line);
        text = rest;
    }
    if !text.is_empty() {
        result.push(text);
    }
    result
}

pub(super) fn words(text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut whitespace = false;
    for (i, ch) in text.char_indices() {
        if whitespace != ch.is_whitespace() {
            if i != start {
                result.push(&text[start..i]);
            }
            start = i;
            whitespace = !whitespace;
        }
    }
    if start < text.len() {
        result.push(&text[start..]);
    }
    result
}

pub(super) fn compare<'a>(
    left: &[&'a str],
    right: &[&'a str],
    mut emit: impl FnMut(Change, &'a str),
) {
    let prefix = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    let (common, left) = left.split_at(prefix);
    for token in common {
        emit(Change::Equal, token);
    }
    let right = &right[prefix..];
    let suffix = left
        .iter()
        .rev()
        .zip(right.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (left, common) = left.split_at(left.len() - suffix);
    let right = &right[..right.len() - suffix];

    let mut matches = Vec::new();
    if !left.is_empty() && !right.is_empty() && !shortest_path(left, right, &mut matches) {
        greedy_matches(left, right, &mut matches);
    }
    let (mut x, mut y) = (0, 0);
    for (i, j) in matches.into_iter().chain([(left.len(), right.len())]) {
        for token in &left[x..i] {
            emit(Change::Delete, token);
        }
        for token in &right[y..j] {
            emit(Change::Insert, token);
        }
        if i < left.len() {
            emit(Change::Equal, left[i]);
        }
        x = i + 1;
        y = j + 1;
    }
    for token in common {
        emit(Change::Equal, token);
    }
}

// Myers' furthest-reaching paths. At edit distance d, slot k represents
// k deletions and d-k insertions. Record just the final left index in each
// slot. The edit limit caps the triangular history at 33,153 entries.
const MAX_EDITS: usize = 256;

fn shortest_path(left: &[&str], right: &[&str], matches: &mut Vec<(usize, usize)>) -> bool {
    if left.len().abs_diff(right.len()) > MAX_EDITS {
        return false;
    }
    // The common prefix is already consumed.
    let mut history = vec![0];
    for d in 1..=MAX_EDITS {
        for k in 0..=d {
            let (mut x, mut y, _) = step(&history, d, k);
            while x < left.len() && y < right.len() && left[x] == right[y] {
                x += 1;
                y += 1;
            }
            history.push(x);
            if x == left.len() && y == right.len() {
                let mut k = k;
                for d in (1..=d).rev() {
                    let (start, _, deleted) = step(&history, d, k);
                    while x > start {
                        x -= 1;
                        y -= 1;
                        matches.push((x, y));
                    }
                    if deleted {
                        x -= 1;
                        k -= 1;
                    } else {
                        y -= 1;
                    }
                }
                matches.reverse();
                return true;
            }
        }
    }
    false
}

// Select the predecessor reaching furthest along this diagonal. Use the
// same tie-break when tracing backwards so repeated tokens stay aligned.
fn step(history: &[usize], d: usize, k: usize) -> (usize, usize, bool) {
    let base = (d - 1) * d / 2;
    let deleted = k == d || (k > 0 && history[base + k - 1] >= history[base + k]);
    let x = if deleted {
        history[base + k - 1] + 1
    } else {
        history[base + k]
    };
    (x, x - k + (d - k), deleted)
}

// For divergent files, take the nearest available match from either side.
// Positions stay sorted, even for thousands of copies of a single line.
// The script may be longer than optimal but the indexes use linear space.
fn greedy_matches(left: &[&str], right: &[&str], matches: &mut Vec<(usize, usize)>) {
    fn index<'a>(tokens: &[&'a str]) -> FxHashMap<&'a str, Vec<usize>> {
        let mut positions = FxHashMap::default();
        for (i, &token) in tokens.iter().enumerate() {
            positions.entry(token).or_insert_with(Vec::new).push(i);
        }
        positions
    }
    fn next(positions: &FxHashMap<&str, Vec<usize>>, token: &str, from: usize) -> Option<usize> {
        let list = positions.get(token)?;
        list.get(list.partition_point(|&i| i < from)).copied()
    }

    let old = index(left);
    let Some(mut y) = right.iter().position(|token| old.contains_key(token)) else {
        return;
    };
    let new = index(right);
    let mut x = 0;
    while x < left.len() && y < right.len() {
        if left[x] == right[y] {
            matches.push((x, y));
            x += 1;
            y += 1;
        } else if let Some(i) = next(&old, right[y], x) {
            // Skip left tokens with no counterpart. Each lookup consumes a
            // token, so a long line opposite many small edits is hashed once
            // per index or search, never once per edit.
            let alternative = (x..i).find_map(|k| next(&new, left[k], y).map(|j| (k, j)));
            if let Some((k, j)) = alternative
                && j - y < i - k
            {
                x = k;
                y = j;
            } else {
                x = i;
            }
        } else {
            y += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent dynamic-programming oracle for small inputs. Repeated
    /// tokens can have multiple equally short, valid alignments.
    fn edit_count(left: &[&str], right: &[&str]) -> usize {
        let mut row: Vec<_> = (0..=right.len()).collect();
        for (i, a) in left.iter().enumerate() {
            let mut diagonal = i;
            row[0] = i + 1;
            for (j, b) in right.iter().enumerate() {
                let cost = if a == b {
                    diagonal
                } else {
                    1 + row[j].min(row[j + 1])
                };
                diagonal = std::mem::replace(&mut row[j + 1], cost);
            }
        }
        row[right.len()]
    }

    fn replay(left: &[&str], right: &[&str]) -> usize {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut edits = 0;
        compare(left, right, |change, token| {
            if change != Change::Insert {
                before.push(token);
            }
            if change != Change::Delete {
                after.push(token);
            }
            if change != Change::Equal {
                edits += 1;
            }
        });
        assert_eq!(before, left);
        assert_eq!(after, right);
        edits
    }

    #[test]
    fn small_repetitive_inputs_replay_both_sides_with_minimal_edits() {
        // The leading bit encodes length, including the empty sequence.
        let cases: Vec<Vec<_>> = (1u32..64)
            .map(|bits| {
                (0..bits.ilog2())
                    .map(|i| if bits & (1 << i) == 0 { "a" } else { "b" })
                    .collect()
            })
            .collect();
        for left in &cases {
            for right in &cases {
                assert_eq!(
                    replay(left, right),
                    edit_count(left, right),
                    "{left:?} vs {right:?}"
                );
            }
        }
    }

    #[test]
    fn large_replacements_keep_distant_repeated_context_in_order() {
        let mut left = vec!["old"; 2000];
        let mut right = vec!["new"; 2000];
        for i in (50..1900).step_by(50) {
            left[i] = "context";
            right[i + 30] = "context";
        }
        assert_eq!(replay(&left, &right), 4000 - 2 * 37);
        assert_eq!(replay(&left, &right[100..]), 3900 - 2 * 36);
    }
}
