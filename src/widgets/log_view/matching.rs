#[cfg(any(feature = "devtools", test))]
use super::LogEntry;
use super::buffer::Source;
use super::ring::Ring;
use crate::utils::matcher::Matcher;
#[cfg(any(feature = "devtools", test))]
use crate::utils::matcher::{CaseMatching, MatchMode, Normalization};
use std::sync::Arc;

#[cfg(any(feature = "devtools", test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogSearchResult {
    pub source_index: usize,
    pub hits: Arc<[u32]>,
}

/// A matching entry. Its number stays the same while older entries are evicted.
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub number: u64,
    pub hits: Arc<[u32]>,
}

#[derive(Default)]
pub(super) struct FilterBatch {
    pub rows: Ring<Row>,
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
    let mut hits = Vec::new();
    entries
        .iter()
        .enumerate()
        .filter_map(|(source_index, entry)| {
            Some(LogSearchResult {
                source_index,
                hits: find(&mut matcher, &entry.message, &mut hits)?,
            })
        })
        .collect()
}

fn find(matcher: &mut Matcher, text: &str, hits: &mut Vec<u32>) -> Option<Arc<[u32]>> {
    hits.clear();
    matcher.indices(text, hits)?;
    Some(if hits.is_empty() {
        Arc::default()
    } else {
        Arc::from(hits.as_slice())
    })
}

/// Search the entries numbered `from` and up, or only `previous` matches when narrowing.
/// Rows keep chronological order.
pub(super) fn filter_entries(
    source: &Source,
    from: u64,
    matcher: &mut Matcher,
    previous: Option<&Ring<Row>>,
) -> FilterBatch {
    let mut hits = Vec::new();
    let mut batch = FilterBatch::default();
    let mut visit = |number: u64| {
        #[cfg(test)]
        {
            batch.examined += 1;
        }
        let entry = source.index(number).and_then(|i| source.entries.get(i));
        if let Some(hits) = entry.and_then(|e| find(matcher, &e.message, &mut hits)) {
            batch.rows.push(Row { number, hits });
        }
    };
    if let Some(previous) = previous {
        previous.iter().for_each(|row| visit(row.number));
    } else {
        (from..source.end()).for_each(visit);
    }
    batch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrowing_preserves_source_indices_and_recomputes_highlights() {
        let entries: Arc<[_]> = ["first", "open", "noise", "options"]
            .map(LogEntry::info)
            .into();
        let source = Source::from(entries);
        let prior = filter_entries(&source, 0, &mut Matcher::fuzzy("op"), None).rows;
        let narrow = filter_entries(&source, 0, &mut Matcher::fuzzy("ops"), Some(&prior)).rows;
        assert_eq!(narrow.len(), 1);
        let row = narrow.get(0).unwrap();
        assert_eq!(row.number, 3);
        assert_eq!(&*row.hits, &[0, 1, 6]);
    }
}
