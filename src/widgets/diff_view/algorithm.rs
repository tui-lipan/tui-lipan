//! Shared line and word comparison. Tokens borrow the source so equality
//! includes line endings and byte offsets never split a UTF-8 character.

use std::ops::Range;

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

fn common_prefix_len(left: &[&str], right: &[&str]) -> usize {
    left.iter().zip(right).take_while(|(a, b)| a == b).count()
}

fn common_suffix_len(left: &[&str], right: &[&str]) -> usize {
    left.iter()
        .rev()
        .zip(right.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
}

pub(super) fn compare<'a>(
    left: &[&'a str],
    right: &[&'a str],
    mut emit: impl FnMut(Change, &'a str),
) {
    let prefix = common_prefix_len(left, right);
    let (common, left) = left.split_at(prefix);
    for token in common {
        emit(Change::Equal, token);
    }
    let right = &right[prefix..];
    let suffix = common_suffix_len(left, right);
    let (left, common) = left.split_at(left.len() - suffix);
    let right = &right[..right.len() - suffix];

    if left.is_empty() || right.is_empty() {
        emit_replace(left, right, &mut emit);
    } else {
        let mut matches = Vec::new();
        if shortest_path(left, right, &mut matches) {
            emit_matches(left, right, &matches, &mut emit);
        } else {
            LargeDiff {
                left,
                right,
                stack: Vec::new(),
                matches,
                emit: &mut emit,
            }
            .run();
        }
    }
    for token in common {
        emit(Change::Equal, token);
    }
}

fn emit_replace<'a>(left: &[&'a str], right: &[&'a str], emit: &mut impl FnMut(Change, &'a str)) {
    for &token in left {
        emit(Change::Delete, token);
    }
    for &token in right {
        emit(Change::Insert, token);
    }
}

fn emit_matches<'a>(
    left: &[&'a str],
    right: &[&'a str],
    matches: &[(usize, usize)],
    emit: &mut impl FnMut(Change, &'a str),
) {
    let (mut x, mut y) = (0, 0);
    for (i, j) in matches.iter().copied().chain([(left.len(), right.len())]) {
        for &token in &left[x..i] {
            emit(Change::Delete, token);
        }
        for &token in &right[y..j] {
            emit(Change::Insert, token);
        }
        if i < left.len() {
            emit(Change::Equal, left[i]);
        }
        x = i + 1;
        y = j + 1;
    }
}

// Cap recursive patience partitioning so adversarial inputs that peel one
// unique anchor per level stay bounded in time while realistic code resolves
// in 1-3 passes.
const MAX_PATIENCE_DEPTH: usize = 16;

enum Work {
    Equal(Range<usize>),
    Compare {
        left: Range<usize>,
        right: Range<usize>,
        depth: usize,
    },
}

struct LargeDiff<'s, 'a, F> {
    left: &'s [&'a str],
    right: &'s [&'a str],
    stack: Vec<Work>,
    matches: Vec<(usize, usize)>,
    emit: &'s mut F,
}

impl<'s, 'a, F: FnMut(Change, &'a str)> LargeDiff<'s, 'a, F> {
    fn run(&mut self) {
        // Entry slices are non-empty, have no common prefix/suffix, and
        // already exceeded the top-level Myers edit bound.
        self.partition_or_fallback(0..self.left.len(), 0..self.right.len(), 0);
        while let Some(work) = self.stack.pop() {
            match work {
                Work::Equal(range) => {
                    for &token in &self.left[range] {
                        (self.emit)(Change::Equal, token);
                    }
                }
                Work::Compare { left, right, depth } => {
                    self.compare_range(left, right, depth);
                }
            }
        }
    }

    fn compare_range(&mut self, mut lr: Range<usize>, mut rr: Range<usize>, depth: usize) {
        let prefix = common_prefix_len(&self.left[lr.clone()], &self.right[rr.clone()]);
        for &token in &self.left[lr.start..lr.start + prefix] {
            (self.emit)(Change::Equal, token);
        }
        lr.start += prefix;
        rr.start += prefix;

        let suffix = common_suffix_len(&self.left[lr.clone()], &self.right[rr.clone()]);
        if suffix > 0 {
            self.stack.push(Work::Equal((lr.end - suffix)..lr.end));
            lr.end -= suffix;
            rr.end -= suffix;
        }

        let left_slice = &self.left[lr.clone()];
        let right_slice = &self.right[rr.clone()];
        if left_slice.is_empty() || right_slice.is_empty() {
            emit_replace(left_slice, right_slice, self.emit);
            return;
        }

        self.matches.clear();
        if shortest_path(left_slice, right_slice, &mut self.matches) {
            emit_matches(left_slice, right_slice, &self.matches, self.emit);
        } else {
            self.partition_or_fallback(lr, rr, depth);
        }
    }

    fn partition_or_fallback(&mut self, lr: Range<usize>, rr: Range<usize>, depth: usize) {
        let left_slice = &self.left[lr.clone()];
        let right_slice = &self.right[rr.clone()];
        if depth < MAX_PATIENCE_DEPTH {
            match patience_anchors(left_slice, right_slice) {
                PatienceResult::Disjoint => {
                    emit_replace(left_slice, right_slice, self.emit);
                    return;
                }
                PatienceResult::Anchors(anchors) => {
                    push_partitioned(&mut self.stack, lr, rr, &anchors, depth + 1);
                    return;
                }
                PatienceResult::NoAnchors => {}
            }
        }

        self.matches.clear();
        greedy_matches(left_slice, right_slice, &mut self.matches);
        emit_matches(left_slice, right_slice, &self.matches, self.emit);
    }
}

fn push_gap(stack: &mut Vec<Work>, left: Range<usize>, right: Range<usize>, depth: usize) {
    if !left.is_empty() || !right.is_empty() {
        stack.push(Work::Compare { left, right, depth });
    }
}

fn push_partitioned(
    stack: &mut Vec<Work>,
    lr: Range<usize>,
    rr: Range<usize>,
    anchors: &[(usize, usize)],
    next_depth: usize,
) {
    let Some(&(last_i, last_j)) = anchors.last() else {
        return;
    };
    push_gap(
        stack,
        (lr.start + last_i + 1)..lr.end,
        (rr.start + last_j + 1)..rr.end,
        next_depth,
    );

    let mut idx = anchors.len();
    while idx > 0 {
        idx -= 1;
        let (run_end_i, _) = anchors[idx];
        let (mut run_start_i, mut run_start_j) = anchors[idx];
        while idx > 0 {
            let (prev_i, prev_j) = anchors[idx - 1];
            if prev_i + 1 == run_start_i && prev_j + 1 == run_start_j {
                run_start_i = prev_i;
                run_start_j = prev_j;
                idx -= 1;
            } else {
                break;
            }
        }
        stack.push(Work::Equal(
            (lr.start + run_start_i)..(lr.start + run_end_i + 1),
        ));

        let (gap_l_start, gap_r_start) = if idx > 0 {
            let (prev_i, prev_j) = anchors[idx - 1];
            (lr.start + prev_i + 1, rr.start + prev_j + 1)
        } else {
            (lr.start, rr.start)
        };
        push_gap(
            stack,
            gap_l_start..(lr.start + run_start_i),
            gap_r_start..(rr.start + run_start_j),
            next_depth,
        );
    }
}

#[derive(Clone, Copy)]
enum Occurrence {
    LeftOnly(usize),
    Pair(usize, usize),
    Duplicate,
}

enum PatienceResult {
    Disjoint,
    NoAnchors,
    Anchors(Vec<(usize, usize)>),
}

// Find tokens occurring once on each side and select a longest increasing
// subsequence of `(left_idx, right_idx)` pairs to anchor large comparisons.
fn patience_anchors(left: &[&str], right: &[&str]) -> PatienceResult {
    let mut seen: FxHashMap<&str, Occurrence> = FxHashMap::default();
    for (i, &token) in left.iter().enumerate() {
        seen.entry(token)
            .and_modify(|entry| *entry = Occurrence::Duplicate)
            .or_insert(Occurrence::LeftOnly(i));
    }

    let mut any_common = false;
    for (j, &token) in right.iter().enumerate() {
        if let Some(entry) = seen.get_mut(token) {
            any_common = true;
            *entry = match *entry {
                Occurrence::LeftOnly(i) => Occurrence::Pair(i, j),
                Occurrence::Pair(_, _) | Occurrence::Duplicate => Occurrence::Duplicate,
            };
        }
    }

    if !any_common {
        return PatienceResult::Disjoint;
    }

    let mut pairs: Vec<(usize, usize)> = seen
        .into_values()
        .filter_map(|entry| match entry {
            Occurrence::Pair(i, j) => Some((i, j)),
            Occurrence::LeftOnly(_) | Occurrence::Duplicate => None,
        })
        .collect();
    if pairs.is_empty() {
        return PatienceResult::NoAnchors;
    }
    pairs.sort_unstable_by_key(|&(i, _)| i);
    PatienceResult::Anchors(longest_increasing_pairs(&pairs))
}

fn longest_increasing_pairs(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // `tails[len]` holds the index into `pairs` of the smallest `j` ending a
    // strictly increasing subsequence of length `len + 1`.
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<usize> = vec![usize::MAX; pairs.len()];

    for (idx, &(_, j)) in pairs.iter().enumerate() {
        let pos = if tails.last().is_some_and(|&t| pairs[t].1 < j) {
            tails.len()
        } else {
            tails.partition_point(|&t| pairs[t].1 < j)
        };
        if pos > 0 {
            prev[idx] = tails[pos - 1];
        }
        if pos == tails.len() {
            tails.push(idx);
        } else {
            tails[pos] = idx;
        }
    }

    let mut result = Vec::with_capacity(tails.len());
    let Some(mut cur) = tails.last().copied() else {
        return result;
    };
    while cur != usize::MAX {
        result.push(pairs[cur]);
        cur = prev[cur];
    }
    result.reverse();
    result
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

    #[test]
    fn swapped_functions_beyond_myers_limit_preserve_unchanged_middle() {
        let make_fn = |name: &str, len: usize| -> Vec<String> {
            let mut out = Vec::with_capacity(len);
            out.push(format!("fn {name}() {{\n"));
            for i in 0..len - 2 {
                out.push(format!("    let {name}_v{i} = {i};\n"));
            }
            out.push("}\n".to_string());
            out
        };

        let first = make_fn("first", 70);
        let last = make_fn("last", 70);
        let mut middle = Vec::with_capacity(1000);
        for f in 0..25 {
            middle.extend(make_fn(&format!("mid_{f}"), 40));
        }
        assert_eq!(middle.len(), 1000);

        let left_owned: Vec<String> = first.iter().chain(&middle).chain(&last).cloned().collect();
        let right_owned: Vec<String> = last.iter().chain(&middle).chain(&first).cloned().collect();
        let left: Vec<&str> = left_owned.iter().map(String::as_str).collect();
        let right: Vec<&str> = right_owned.iter().map(String::as_str).collect();

        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut edits = 0usize;
        let mut equal_middle = 0usize;
        let mut left_idx = 0usize;
        compare(&left, &right, |change, token| match change {
            Change::Equal => {
                if (70..1070).contains(&left_idx) {
                    equal_middle += 1;
                }
                before.push(token);
                after.push(token);
                left_idx += 1;
            }
            Change::Delete => {
                before.push(token);
                edits += 1;
                left_idx += 1;
            }
            Change::Insert => {
                after.push(token);
                edits += 1;
            }
        });
        assert_eq!(before, left);
        assert_eq!(after, right);
        assert_eq!(
            equal_middle, 1000,
            "expected all 1000 unchanged middle lines preserved, got {equal_middle} (edits={edits})"
        );
        assert_eq!(edits, 276, "expected optimal 276 edits, got {edits}");
    }

    #[test]
    fn large_multi_block_move_and_insertions_preserve_unchanged_regions() {
        let block = |prefix: &str, count: usize| -> Vec<String> {
            (0..count).map(|i| format!("{prefix}_line_{i}\n")).collect()
        };

        let removed = block("removed", 100);
        let section_a = block("sec_a", 400);
        let inserted = block("inserted", 300);
        let section_b = block("sec_b", 400);
        let moved = block("moved", 80);
        let section_c = block("sec_c", 400);

        let left_owned: Vec<String> = removed
            .iter()
            .chain(&section_a)
            .chain(&section_b)
            .chain(&section_c)
            .chain(&moved)
            .cloned()
            .collect();
        let right_owned: Vec<String> = section_a
            .iter()
            .chain(&inserted)
            .chain(&section_b)
            .chain(&moved)
            .chain(&section_c)
            .cloned()
            .collect();
        let left: Vec<&str> = left_owned.iter().map(String::as_str).collect();
        let right: Vec<&str> = right_owned.iter().map(String::as_str).collect();

        // Expected optimal edits: 100 deleted + 300 inserted + 80 moved out + 80 moved in = 560.
        assert_eq!(replay(&left, &right), 560);
    }

    #[test]
    fn recursive_patience_anchors_align_regionally_unique_lines() {
        // Two identical modules separated by a unique divider: every line inside
        // each module appears twice globally, so depth 0 can only split on the
        // divider; depth 1 then finds the regionally unique lines inside each half.
        let body: Vec<String> = (0..300)
            .map(|i| format!("    shared_body_{i}();\n"))
            .collect();
        let make_edge = |tag: &str, len: usize| -> Vec<String> {
            (0..len).map(|i| format!("    {tag}_{i}();\n")).collect()
        };

        let fn_a = make_edge("edge_a", 80);
        let fn_b = make_edge("edge_b", 80);
        let divider = vec!["// unique global divider\n".to_string()];

        let left_owned: Vec<String> = fn_a
            .iter()
            .chain(&body)
            .chain(&fn_b)
            .chain(&divider)
            .chain(&fn_a)
            .chain(&body)
            .chain(&fn_b)
            .cloned()
            .collect();
        let right_owned: Vec<String> = fn_b
            .iter()
            .chain(&body)
            .chain(&fn_a)
            .chain(&divider)
            .chain(&fn_b)
            .chain(&body)
            .chain(&fn_a)
            .cloned()
            .collect();
        let left: Vec<&str> = left_owned.iter().map(String::as_str).collect();
        let right: Vec<&str> = right_owned.iter().map(String::as_str).collect();

        // Each half swaps two disjoint 80-line blocks (320 edits > MAX_EDITS) around
        // the 300-line body. Total optimal edits: 320 + 320 = 640.
        assert_eq!(replay(&left, &right), 640);
    }

    #[test]
    fn disjoint_repeated_and_cascading_large_inputs_stay_bounded() {
        // Completely disjoint inputs beyond MAX_EDITS.
        let left_disjoint: Vec<String> = (0..500).map(|i| format!("left_{i}\n")).collect();
        let right_disjoint: Vec<String> = (0..500).map(|i| format!("right_{i}\n")).collect();
        let ld: Vec<&str> = left_disjoint.iter().map(String::as_str).collect();
        let rd: Vec<&str> = right_disjoint.iter().map(String::as_str).collect();
        assert_eq!(replay(&ld, &rd), 1000);

        // No unique common anchors anywhere (every common token repeats).
        let mut left_rep = Vec::with_capacity(600);
        let mut right_rep = Vec::with_capacity(600);
        for i in 0..600 {
            if i % 3 == 0 {
                left_rep.push("shared_a");
                right_rep.push("shared_a");
            } else if i % 3 == 1 {
                left_rep.push("shared_b");
                right_rep.push("shared_b");
            } else {
                left_rep.push("only_left");
                right_rep.push("only_right");
            }
        }
        assert_eq!(replay(&left_rep, &right_rep), 400);

        // Adversarial cascading-uniqueness input that would exceed MAX_PATIENCE_DEPTH
        // if recursion were uncapped: each level exposes only one newly unique anchor.
        let levels = MAX_PATIENCE_DEPTH + 20;
        let mut cascade_left = Vec::new();
        let mut cascade_right = Vec::new();
        for i in 0..levels {
            cascade_left.push(format!("L_{i}"));
            cascade_right.push(format!("R_{i}"));
            cascade_left.push(format!("u_{}", i + 1));
            cascade_right.push(format!("u_{}", i + 1));
            cascade_left.push(format!("u_{i}"));
            cascade_right.push(format!("u_{i}"));
            for k in 0..10 {
                cascade_left.push(format!("pad_l_{i}_{k}"));
                cascade_right.push(format!("pad_r_{i}_{k}"));
            }
        }
        let cl: Vec<&str> = cascade_left.iter().map(String::as_str).collect();
        let cr: Vec<&str> = cascade_right.iter().map(String::as_str).collect();
        let edits = replay(&cl, &cr);
        assert!(edits < cl.len() + cr.len());
    }

    #[test]
    fn large_word_diff_swapped_ends_preserves_unchanged_middle() {
        let mut prefix_a = String::new();
        let mut prefix_b = String::new();
        let mut middle = String::new();
        for i in 0..80 {
            prefix_a.push_str(&format!("alpha{i} "));
            prefix_b.push_str(&format!("omega{i} "));
        }
        for i in 0..300 {
            middle.push_str(&format!("mid{i} "));
        }
        let left_text = format!("{prefix_a}{middle}{prefix_b}");
        let right_text = format!("{prefix_b}{middle}{prefix_a}");
        let left_words = words(&left_text);
        let right_words = words(&right_text);

        // 80 words + 80 spaces at each end, swapped around 300 words + 300 spaces.
        // Preserving all 600 middle tokens leaves <= 320 word edits (spaces match).
        let edits = replay(&left_words, &right_words);
        assert!(
            edits <= 320,
            "expected middle words preserved (edits <= 320), got {edits}"
        );
    }
}
