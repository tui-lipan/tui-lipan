pub mod canonical;
pub mod expected;
pub mod metrics;
pub mod runner;
pub mod workloads;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::canonical::{CanonicalCell, ViewportMirror, normalized_text_digest};
    use crate::expected::{check_lines_match, expected_styled_viewport};
    use crate::workloads::{
        APP_RECORDINGS, FIXED_CASES, LATENCY_CASES, MEMORY_CASES, OBSERVE_CASES, RESIZE_SPECS,
        VARIABLE_CASES, build_extract_workload, build_feed_input, build_latency_workload,
        build_resize_workload, default_corpus_dir, split_variable_chunks,
    };

    #[test]
    fn fixed_and_variable_case_counts_match_specification() {
        assert_eq!(FIXED_CASES.len(), 56);
        assert_eq!(FIXED_CASES.iter().filter(|c| c.orig21).count(), 21);
        let uniq_fixed: HashSet<_> = FIXED_CASES
            .iter()
            .map(|c| (c.input, c.chunk_bytes))
            .collect();
        assert_eq!(uniq_fixed.len(), 56);

        assert_eq!(VARIABLE_CASES.len(), 24);
        let uniq_var: HashSet<_> = VARIABLE_CASES
            .iter()
            .map(|c| (c.input, c.max_chunk))
            .collect();
        assert_eq!(uniq_var.len(), 24);
    }

    #[test]
    fn generator_byte_sizes_match_historical_matrix() {
        let corpus = default_corpus_dir();
        let expected_sizes = [
            ("plain", 4_194_322),
            ("mixed", 4_194_820),
            ("two", 4_194_680),
            ("bare", 4_194_344),
            ("unique", 4_244_537),
            ("sync", 4_199_443),
            ("raw", 4_198_769),
            ("latin", 4_194_372),
            ("cyr", 4_194_395),
            ("east", 4_194_333),
            ("em", 4_194_360),
            ("cjk", 4_455_000),
            ("emoji", 3_500_008),
            ("nvim", 2_157_184),
            ("btop", 2_304_896),
            ("nvim-once", 16_853),
        ];
        for (name, expected) in expected_sizes {
            let bytes = build_feed_input(name, &corpus);
            assert_eq!(bytes.len(), expected, "byte size mismatch for {name}");
        }
        assert!(build_feed_input("changing-lines", &corpus).len() > 4_800_000);
        assert!(build_feed_input("random-rgb", &corpus).len() > 4_200_000);
    }

    #[test]
    fn variable_chunker_is_lossless_and_deterministic() {
        let corpus = default_corpus_dir();
        let bytes = build_feed_input("nvim-once", &corpus);
        let a = split_variable_chunks(&bytes, 31, 56_789_123);
        let b = split_variable_chunks(&bytes, 31, 56_789_123);
        assert_eq!(a, b);
        assert!(a.iter().all(|c| !c.is_empty() && c.len() <= 31));
        let joined: Vec<u8> = a.iter().flat_map(|c| c.iter().copied()).collect();
        assert_eq!(joined, bytes);
    }

    #[test]
    fn all_corpus_recordings_and_secondary_generators_exist() {
        let corpus = default_corpus_dir();
        for rec in APP_RECORDINGS {
            let path = corpus.join(rec.filename);
            assert!(path.exists(), "missing corpus fixture {}", path.display());
        }
        for case in LATENCY_CASES {
            let w = build_latency_workload(case);
            assert_eq!(w.writes.len(), 4_000);
        }
        assert_eq!(MEMORY_CASES.len(), 2);
        for spec in RESIZE_SPECS {
            let (bytes, expected) = build_resize_workload(*spec);
            assert!(!bytes.is_empty());
            assert_eq!(expected.len(), spec.line_count);
            assert!(check_lines_match(&expected.join("\n"), &expected, true).is_ok());
        }
        for case in OBSERVE_CASES {
            if case.starts_with("extract-") {
                let (bytes, expected, _, _) = build_extract_workload(case);
                assert!(!bytes.is_empty());
                assert!(!expected.is_empty());
            }
        }
    }

    #[test]
    fn canonical_digest_is_deterministic() {
        let vp1 = expected_styled_viewport(0, 0);
        let vp2 = expected_styled_viewport(0, 0);
        assert_eq!(vp1.digest(), vp2.digest());
        let mut vp3 = vp1.clone();
        vp3.row_mut(0)[0] = CanonicalCell::default();
        assert_ne!(vp1.digest(), vp3.digest());
        assert_eq!(
            normalized_text_digest("abc  \ndef\n\n\n"),
            normalized_text_digest("abc\ndef")
        );
        let empty = ViewportMirror::new(2, 2);
        assert_eq!(empty.cells.len(), 4);
    }
}
