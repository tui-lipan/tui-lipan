//! Alignment contracts relied on by DiffView, including repeated-line anchors.
pub(super) use lipan_diff::{Change, compare, compare_lines, words};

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

        // Each half swaps two disjoint 80-line blocks (320 edits) around
        // the 300-line body. Total optimal edits: 320 + 320 = 640.
        assert_eq!(replay(&left, &right), 640);
    }

    #[test]
    fn disjoint_repeated_and_cascading_large_inputs_stay_bounded() {
        // Completely disjoint inputs beyond the local edit search.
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

        // Adversarial cascading-uniqueness input that would exceed a typical depth cap
        // if recursion were uncapped: each level exposes only one newly unique anchor.
        let levels = 48;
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
