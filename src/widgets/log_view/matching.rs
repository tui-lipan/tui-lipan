use super::LogEntry;
use crate::utils::matcher::{CaseMatching, MatchMode, Matcher, Normalization};

#[derive(Clone, Debug, Default)]
pub struct LogSearchResult {
    pub source_index: usize,
    pub hits: Vec<u32>,
}

pub fn match_logs(
    entries: &[LogEntry],
    query: &str,
    mode: MatchMode,
    case_matching: CaseMatching,
    normalization: Normalization,
) -> Vec<LogSearchResult> {
    let query = query.trim();
    if query.is_empty() {
        return entries
            .iter()
            .enumerate()
            .map(|(index, _)| LogSearchResult {
                source_index: index,
                hits: Vec::new(),
            })
            .collect();
    }

    let mut matcher = Matcher::new(query, mode, case_matching, normalization);
    let mut hits = Vec::new();
    entries
        .iter()
        .enumerate()
        .filter_map(|(source_index, entry)| {
            matcher.indices(&entry.message, &mut hits)?;
            Some(LogSearchResult {
                source_index,
                hits: std::mem::take(&mut hits),
            })
        })
        .collect()
}
