use super::LogEntry;
use crate::utils::matcher::Matcher;
#[cfg(any(feature = "devtools", test))]
use crate::utils::matcher::{CaseMatching, MatchMode, Normalization};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogSearchResult {
    pub source_index: usize,
    pub hits: Vec<u32>,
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
    filter_entries(entries, &mut matcher, None)
}

/// Candidate indices always refer to the unfiltered entries, even after
/// several rounds of narrowing. Keep chronological order throughout.
pub(super) fn filter_entries(
    entries: &[LogEntry],
    matcher: &mut Matcher,
    previous: Option<&[LogSearchResult]>,
) -> Vec<LogSearchResult> {
    let mut hits = Vec::new();
    let mut results = Vec::new();
    let mut visit = |source_index: usize| {
        if matcher
            .indices(&entries[source_index].message, &mut hits)
            .is_some()
        {
            results.push(LogSearchResult {
                source_index,
                hits: std::mem::take(&mut hits),
            });
        }
    };
    if let Some(previous) = previous {
        for row in previous {
            visit(row.source_index);
        }
    } else {
        (0..entries.len()).for_each(visit);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrowing_preserves_source_indices_and_recomputes_highlights() {
        let entries = ["first", "open", "noise", "options"].map(LogEntry::info);
        let prior = filter_entries(&entries, &mut Matcher::fuzzy("op"), None);
        let narrow = filter_entries(&entries, &mut Matcher::fuzzy("ops"), Some(&prior));
        assert_eq!(narrow.len(), 1);
        assert_eq!(narrow[0].source_index, 3);
        assert_eq!(narrow[0].hits, [0, 1, 6]);
    }
}
