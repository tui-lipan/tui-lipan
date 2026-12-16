use super::LogEntry;
use crate::utils::matcher::Matcher;
#[cfg(any(feature = "devtools", test))]
use crate::utils::matcher::{CaseMatching, MatchMode, Normalization};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogSearchResult {
    pub source_index: usize,
    // A displayed frame can still own the old map while the stream advances.
    pub hits: Arc<[u32]>,
}

#[derive(Default)]
pub(super) struct FilterBatch {
    pub rows: Vec<LogSearchResult>,
    #[cfg(test)]
    pub examined: usize,
}

#[cfg(any(feature = "devtools", test))]
pub fn match_logs(
    entries: &[LogEntry],
    query: &str,
    mode: MatchMode,
    case_matching: CaseMatching,
    normalization: Normalization,
) -> Vec<LogSearchResult> {
    let mut matcher = Matcher::new(query.trim(), mode, case_matching, normalization);
    filter_entries(entries, 0, &mut matcher, None).rows
}

/// Candidate indices always refer to the unfiltered entries, even after
/// several rounds of narrowing. Keep chronological order throughout.
pub(super) fn filter_entries(
    entries: &[LogEntry],
    start: usize,
    matcher: &mut Matcher,
    previous: Option<&[LogSearchResult]>,
) -> FilterBatch {
    let mut hits = Vec::new();
    let mut batch = FilterBatch::default();
    let mut visit = |source_index: usize| {
        #[cfg(test)]
        {
            batch.examined += 1;
        }
        if matcher
            .indices(&entries[source_index].message, &mut hits)
            .is_some()
        {
            batch.rows.push(LogSearchResult {
                source_index,
                hits: if hits.is_empty() {
                    Arc::default()
                } else {
                    Arc::from(hits.as_slice())
                },
            });
            hits.clear();
        }
    };
    if let Some(previous) = previous {
        for row in previous {
            visit(row.source_index);
        }
    } else {
        (start..entries.len()).for_each(visit);
    }
    batch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrowing_preserves_source_indices_and_recomputes_highlights() {
        let entries = ["first", "open", "noise", "options"].map(LogEntry::info);
        let prior = filter_entries(&entries, 0, &mut Matcher::fuzzy("op"), None).rows;
        let narrow = filter_entries(&entries, 0, &mut Matcher::fuzzy("ops"), Some(&prior)).rows;
        assert_eq!(narrow.len(), 1);
        assert_eq!(narrow[0].source_index, 3);
        assert_eq!(&*narrow[0].hits, &[0, 1, 6]);
    }
}
