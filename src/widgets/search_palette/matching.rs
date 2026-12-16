use std::sync::{Arc, OnceLock};

use super::{SearchItem, SearchMatchMode};
use crate::utils::matcher::{
    CaseMatching, MatchMode, Matcher, Normalization, PreparedText, contiguous,
};

#[derive(Clone, Debug, Default)]
pub(super) struct SearchResult {
    pub(super) item_index: usize,
    pub(super) score: u32,
    pub(super) label_hits: Vec<u32>,
    pub(super) description_hits: Vec<u32>,
    pub(super) description_right_hits: Vec<u32>,
}

#[derive(Clone, Debug)]
pub(super) struct SearchEntry {
    label: Arc<str>,
    description: Option<Arc<str>>,
    description_right: Option<Arc<str>>,
    aliases: Vec<Arc<str>>,
}

pub(super) fn build_search_entries<T>(items: &[SearchItem<T>]) -> Vec<SearchEntry> {
    items
        .iter()
        .map(|item| SearchEntry {
            label: item.label.clone(),
            description: item.description.as_ref().and_then(|d| d.left.clone()),
            description_right: item
                .description
                .as_ref()
                .filter(|d| d.right_searchable)
                .and_then(|d| d.right.clone()),
            aliases: item.aliases.clone(),
        })
        .collect()
}

pub(super) fn all_item_results(len: usize) -> Vec<SearchResult> {
    (0..len)
        .map(|index| SearchResult {
            item_index: index,
            score: 0,
            label_hits: Vec::new(),
            description_hits: Vec::new(),
            description_right_hits: Vec::new(),
        })
        .collect()
}

pub(super) fn match_items(
    items: &[impl Searchable],
    query: &str,
    mode: SearchMatchMode,
    case_matching: CaseMatching,
    normalization: Normalization,
) -> Vec<SearchResult> {
    let query = query.trim();
    if query.is_empty() {
        return all_item_results(items.len());
    }

    match mode {
        SearchMatchMode::External => all_item_results(items.len()),
        SearchMatchMode::Fuzzy => match_items_fuzzy(
            items,
            Matcher::new(query, MatchMode::Fuzzy, case_matching, normalization),
            None,
            None,
        ),
        SearchMatchMode::Hybrid => hybrid::match_items_hybrid(items, query, case_matching),
    }
}

/// Borrow from either an application item or a worker's Send-safe snapshot.
pub(super) struct Fields<'a> {
    label: &'a str,
    aliases: &'a [Arc<str>],
    description: Option<&'a str>,
    right: Option<&'a str>,
}

pub(super) trait Searchable {
    fn fields(&self) -> Fields<'_>;
}

impl Searchable for SearchEntry {
    fn fields(&self) -> Fields<'_> {
        Fields {
            label: &self.label,
            aliases: &self.aliases,
            description: self.description.as_deref(),
            right: self.description_right.as_deref(),
        }
    }
}

impl<T> Searchable for SearchItem<T> {
    fn fields(&self) -> Fields<'_> {
        Fields {
            label: &self.label,
            aliases: &self.aliases,
            description: self.description.as_ref().and_then(|d| d.left.as_deref()),
            right: self
                .description
                .as_ref()
                .filter(|d| d.right_searchable)
                .and_then(|d| d.right.as_deref()),
        }
    }
}

impl Fields<'_> {
    #[inline]
    fn score<const HIGHLIGHT: bool>(
        &self,
        matcher: &mut Matcher,
        prepared_label: Option<&PreparedText>,
        result: &mut SearchResult,
        alias_hits: &mut Vec<u32>,
    ) -> Option<u32> {
        let primary = |matcher: &mut Matcher, field: &str, hits: &mut Vec<u32>, visible: bool| {
            let (score, contiguous) = if HIGHLIGHT && visible {
                let score = match prepared_label {
                    Some(label) => matcher.indices_prepared(label, hits)?,
                    None => matcher.indices(field, hits)?,
                };
                (score, contiguous(field, hits))
            } else {
                matcher.score(field, hits)?
            };
            Some(if contiguous {
                score.saturating_add(score / 2)
            } else {
                score
            })
        };

        // A label hit always wins, so aliases only matter on a label miss.
        let label = primary(matcher, self.label, &mut result.label_hits, true);
        let mut score = if let Some(score) = label {
            Some(score.saturating_add(1 << 28))
        } else {
            self.aliases
                .iter()
                .filter_map(|alias| primary(matcher, alias, alias_hits, false))
                .max()
        };
        for (text, hits) in [
            (self.description, &mut result.description_hits),
            (self.right, &mut result.description_right_hits),
        ] {
            if let Some(text) = text
                && let Some(extra) = matcher.indices(text, hits)
            {
                score = Some(score.unwrap_or_default().saturating_add(extra));
            }
        }
        score
    }
}

/// Send-safe fields shared by successive background jobs. Prepare a large
/// palette's labels once, on the thread that performs the first fuzzy scan.
pub(super) struct Snapshot {
    entries: Vec<SearchEntry>,
    labels: OnceLock<Vec<PreparedText>>,
}

impl Snapshot {
    pub(super) fn new<T>(items: &[SearchItem<T>]) -> Self {
        Self {
            entries: build_search_entries(items),
            labels: OnceLock::new(),
        }
    }

    pub(super) fn search(&self, search: Search) -> Vec<SearchResult> {
        let labels = if matches!(search, Search::Fuzzy { .. })
            && self.entries.len() > super::DEFAULT_SYNC_MATCH_LIMIT
        {
            Some(
                self.labels
                    .get_or_init(|| {
                        self.entries
                            .iter()
                            .map(|item| PreparedText::new(item.label.clone()))
                            .collect()
                    })
                    .as_slice(),
            )
        } else {
            None
        };
        search.run(&self.entries, labels)
    }
}

pub(super) enum Search {
    Fuzzy {
        matcher: Matcher,
        candidates: Option<Vec<usize>>,
    },
    Hybrid {
        query: Arc<str>,
        case: CaseMatching,
    },
}

impl Search {
    pub(super) fn run(
        self,
        items: &[impl Searchable],
        labels: Option<&[PreparedText]>,
    ) -> Vec<SearchResult> {
        match self {
            Self::Fuzzy {
                matcher,
                candidates,
            } => match_items_fuzzy(items, matcher, labels, candidates.as_deref()),
            Self::Hybrid { query, case } => hybrid::match_items_hybrid(items, query.trim(), case),
        }
    }
}

fn match_items_fuzzy(
    items: &[impl Searchable],
    mut matcher: Matcher,
    labels: Option<&[PreparedText]>,
    candidates: Option<&[usize]>,
) -> Vec<SearchResult> {
    let mut results = Vec::new();
    let mut alias_hits = Vec::new();
    let visit = |item_index: usize| {
        let fields = items[item_index].fields();
        let mut result = SearchResult {
            item_index,
            ..SearchResult::default()
        };
        if let Some(score) = fields.score::<true>(
            &mut matcher,
            labels.map(|labels| &labels[item_index]),
            &mut result,
            &mut alias_hits,
        ) {
            result.score = score;
            results.push(result);
        }
    };
    match candidates {
        Some(indices) => indices.iter().copied().for_each(visit),
        None => (0..items.len()).for_each(visit),
    }
    results.sort_unstable_by_key(|r| (std::cmp::Reverse(r.score), r.item_index));
    results
}

/// Ranking needs only the index and score. Reuse the same hit buffers for
/// every item and avoid cloning the labels, descriptions and aliases.
pub(super) fn fuzzy_scores<T>(items: &[SearchItem<T>], query: &str) -> Vec<(usize, u32)> {
    let mut matcher = Matcher::new(
        query,
        MatchMode::Fuzzy,
        CaseMatching::Smart,
        Normalization::Smart,
    );
    let mut result = SearchResult::default();
    let mut alias_hits = Vec::new();
    let mut scores = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let fields = item.fields();
        if let Some(score) = fields.score::<false>(&mut matcher, None, &mut result, &mut alias_hits)
        {
            scores.push((i, score));
        }
    }
    // Preserve input order for ties. Stable sorting can group equal scores in bulk.
    scores.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
    scores
}

/// Hybrid matching: exact/prefix/word-prefix/substring/fuzzy tiers evaluated
/// together, per field, so a real substring/prefix match always outranks a
/// fuzzy one and weak scattered fuzzy matches are rejected.
mod hybrid {
    use crate::utils::matcher::{CaseMatching, MatchMode, Matcher, Normalization};

    use super::{Fields, SearchResult, Searchable};

    /// Priority tier a field match falls into. Ordered so that `Ord`
    /// comparison (and the numeric `rank`) directly encodes the required
    /// priority: Exact > Prefix > WordPrefix > Substring > Fuzzy.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum MatchTier {
        Fuzzy,
        Substring,
        WordPrefix,
        Prefix,
        Exact,
    }

    impl MatchTier {
        fn rank(self) -> u32 {
            match self {
                MatchTier::Fuzzy => 0,
                MatchTier::Substring => 1,
                MatchTier::WordPrefix => 2,
                MatchTier::Prefix => 3,
                MatchTier::Exact => 4,
            }
        }
    }

    /// Which searchable field a candidate haystack belongs to. Drives both
    /// the field weight and which tiers are attempted: keybinding-style hints
    /// only use exact/substring matching.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum FieldRole {
        /// Canonical item label: highest weight among primary fields.
        Label,
        /// Hidden synonyms. Same tier ladder as labels; label hits carry a
        /// bonus so any visible-label match outranks a synonym-only hit.
        Alias,
        /// Description text.
        Description,
        /// Right-hand hint (e.g. a keybinding). Exact/substring only.
        Hint,
    }

    impl FieldRole {
        fn weight(self) -> f64 {
            match self {
                FieldRole::Label => 3.0,
                FieldRole::Alias => 2.0,
                FieldRole::Description => 1.0,
                FieldRole::Hint => 1.0,
            }
        }

        fn allow_word_prefix_and_fuzzy(self) -> bool {
            !matches!(self, FieldRole::Hint)
        }
    }

    /// A single field's match result: the tier it was accepted at, a
    /// within-tier quality in roughly `0.0..=1.2`, and the matched character
    /// indices (used for highlighting).
    struct FieldMatch {
        tier: MatchTier,
        quality: f64,
        hits: Vec<u32>,
    }

    struct DistributedMatch {
        score: f64,
        label_hits: Vec<u32>,
        description_hits: Vec<u32>,
        description_right_hits: Vec<u32>,
    }

    /// Tier contribution dwarfs weight, which in turn dwarfs quality, so
    /// match-type priority always wins, field weight is the tie-breaker
    /// across tiers-equal fields, and quality only fine-tunes within that.
    const TIER_UNIT: f64 = 1_000_000.0;
    const WEIGHT_UNIT: f64 = 1_000.0;
    const QUALITY_UNIT: f64 = 500.0;

    /// Minimum composite quality (density, span, start position, and
    /// word-boundary cohesion) a fuzzy candidate must clear to be accepted.
    /// Tuned so that abbreviation-style matches like `prd` -> `production`
    /// pass while sparse, multi-word matches like `layo` -> `Enable pane
    /// synchronization` are rejected.
    const FUZZY_QUALITY_THRESHOLD: f64 = 0.45;

    /// Added to every label hit so a visible-label match always outranks a
    /// synonym-only alias hit, regardless of tier. Larger than the Exact→Fuzzy
    /// tier span (`4 * TIER_UNIT`) plus weight/quality headroom.
    const LABEL_MATCH_BONUS: f64 = 10.0 * TIER_UNIT;

    fn field_total(tier: MatchTier, quality: f64, role: FieldRole) -> f64 {
        tier.rank() as f64 * TIER_UNIT
            + role.weight() * WEIGHT_UNIT
            + quality.clamp(0.0, 1.5) * QUALITY_UNIT
    }

    fn respects_case(case_matching: CaseMatching, query: &str) -> bool {
        match case_matching {
            CaseMatching::Respect => true,
            CaseMatching::Ignore => false,
            CaseMatching::Smart => query.chars().any(char::is_uppercase),
        }
    }

    fn fold_char(c: char, respect_case: bool) -> char {
        if respect_case {
            c
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    }

    /// Splits `chars` into `[start, end)` ranges of contiguous alphanumeric
    /// runs, treating any other character (space, `-`, `_`, `/`, punctuation)
    /// as a word boundary.
    fn split_words(chars: &[char]) -> Vec<(usize, usize)> {
        let mut words = Vec::new();
        let mut start = None;
        for (i, c) in chars.iter().enumerate() {
            if c.is_alphanumeric() {
                if start.is_none() {
                    start = Some(i);
                }
            } else if let Some(s) = start.take() {
                words.push((s, i));
            }
        }
        if let Some(s) = start {
            words.push((s, chars.len()));
        }
        words
    }

    /// Finds the first word whose prefix matches `query`, returning
    /// `(word_start, word_len, word_index, word_count)`.
    fn find_word_prefix(hay: &[char], query: &[char]) -> Option<(usize, usize, usize, usize)> {
        let words = split_words(hay);
        let count = words.len();
        for (idx, &(s, e)) in words.iter().enumerate() {
            let word_len = e - s;
            if word_len >= query.len() && hay[s..s + query.len()] == query[..] {
                return Some((s, word_len, idx, count));
            }
        }
        None
    }

    /// Finds the first contiguous occurrence of `query` anywhere in `hay`.
    fn find_contiguous(hay: &[char], query: &[char]) -> Option<usize> {
        if query.is_empty() || hay.len() < query.len() {
            return None;
        }
        (0..=hay.len() - query.len()).find(|&i| hay[i..i + query.len()] == query[..])
    }

    /// Finds a contiguous query after removing non-alphanumeric separators
    /// from the field, while retaining original indices for highlighting.
    fn find_separator_insensitive(
        hay: &[char],
        query: &[char],
    ) -> Option<(usize, usize, Vec<u32>)> {
        if query.is_empty() || query.iter().any(|c| !c.is_alphanumeric()) {
            return None;
        }

        let compact: Vec<(usize, char)> = hay
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, c)| c.is_alphanumeric())
            .collect();
        if compact.len() == hay.len() {
            return None;
        }

        let compact_chars: Vec<char> = compact.iter().map(|(_, c)| *c).collect();
        let start = find_contiguous(&compact_chars, query)?;
        let hits = compact[start..start + query.len()]
            .iter()
            .map(|(original_index, _)| *original_index as u32)
            .collect();
        Some((start, compact.len(), hits))
    }

    /// Fraction of `hits` that fall within the single word most of them land
    /// in. `1.0` when every hit stays inside one word; lower as hits spread
    /// across more words.
    fn word_fraction_for_hits(hits: &[u32], words: &[(usize, usize)]) -> f64 {
        if hits.is_empty() || words.is_empty() {
            return 0.0;
        }
        let mut counts = vec![0usize; words.len()];
        for &h in hits {
            let h = h as usize;
            if let Some(word_idx) = words.iter().position(|&(s, e)| h >= s && h < e) {
                counts[word_idx] += 1;
            }
        }
        let max_count = counts.into_iter().max().unwrap_or(0);
        max_count as f64 / hits.len() as f64
    }

    /// Composite quality score (`0.0..~1.2`) for a fuzzy match: rewards tight
    /// density and short spans, an early start, a decent matcher score, and
    /// staying mostly within a single word; penalizes the opposite.
    fn fuzzy_quality(matcher_score: u32, hits: &[u32], query_len: usize, hay: &[char]) -> f64 {
        let Some(&first) = hits.first() else {
            return 0.0;
        };
        let last = *hits.last().unwrap();
        let span = (last - first + 1) as f64;
        let density = query_len as f64 / span;
        let start_score = 1.0 / (1.0 + first as f64 / 10.0);
        let span_score = 1.0 / (1.0 + (span - query_len as f64).max(0.0) / 8.0);
        let matcher_norm = (matcher_score as f64 / (query_len.max(1) as f64 * 48.0)).min(1.2);

        let words = split_words(hay);
        let word_fraction = word_fraction_for_hits(hits, &words);

        let base = 0.30 * density + 0.25 * span_score + 0.20 * start_score + 0.25 * matcher_norm;
        base * word_fraction.clamp(0.35, 1.0).powf(1.4)
    }

    fn fuzzy_field_hits(haystack: &str, matcher: &mut Matcher) -> Option<(u32, Vec<u32>)> {
        let mut hits = Vec::new();
        let score = matcher.indices(haystack, &mut hits)?;
        Some((score, hits))
    }

    /// Classifies a single field independently against `query`, trying tiers
    /// in priority order and stopping at the first that matches (so a real
    /// prefix never falls through to a weaker fuzzy score). Exact/prefix/
    /// word-prefix/substring are plain character comparisons; only the fuzzy
    /// tier delegates to the shared matcher and is quality-gated so weak scattered
    /// matches are rejected outright.
    fn classify_field(
        haystack: &str,
        query: &str,
        case_matching: CaseMatching,
        role: FieldRole,
        matcher: &mut Matcher,
    ) -> Option<FieldMatch> {
        if haystack.is_empty() {
            return None;
        }

        let respect_case = respects_case(case_matching, query);
        let hay_folded: Vec<char> = haystack
            .chars()
            .map(|c| fold_char(c, respect_case))
            .collect();
        let query_folded: Vec<char> = query.chars().map(|c| fold_char(c, respect_case)).collect();

        if hay_folded == query_folded {
            return Some(FieldMatch {
                tier: MatchTier::Exact,
                quality: 1.0,
                hits: (0..hay_folded.len() as u32).collect(),
            });
        }

        if hay_folded.len() > query_folded.len()
            && hay_folded[..query_folded.len()] == query_folded[..]
        {
            let hits: Vec<u32> = (0..query_folded.len() as u32).collect();
            let ratio = query_folded.len() as f64 / hay_folded.len() as f64;
            return Some(FieldMatch {
                tier: MatchTier::Prefix,
                quality: ratio.clamp(0.0, 1.0),
                hits,
            });
        }

        if role.allow_word_prefix_and_fuzzy()
            && let Some((word_start, word_len, word_index, word_count)) =
                find_word_prefix(&hay_folded, &query_folded)
        {
            let hits: Vec<u32> =
                (word_start as u32..(word_start + query_folded.len()) as u32).collect();
            let ratio = query_folded.len() as f64 / word_len as f64;
            let position_bonus = 1.0 - (word_index as f64 / word_count.max(1) as f64) * 0.3;
            let quality = (0.7 * ratio + 0.3 * position_bonus).clamp(0.0, 1.0);
            return Some(FieldMatch {
                tier: MatchTier::WordPrefix,
                quality,
                hits,
            });
        }

        if let Some(start) = find_contiguous(&hay_folded, &query_folded) {
            let hits: Vec<u32> = (start as u32..(start + query_folded.len()) as u32).collect();
            let start_score = 1.0 / (1.0 + start as f64 / 10.0);
            let compactness = query_folded.len() as f64 / hay_folded.len() as f64;
            let quality = (0.6 * start_score + 0.4 * compactness).clamp(0.0, 1.0);
            return Some(FieldMatch {
                tier: MatchTier::Substring,
                quality,
                hits,
            });
        }

        if let Some((start, compact_len, hits)) =
            find_separator_insensitive(&hay_folded, &query_folded)
        {
            // Only a whole-field match keeps its tier. Otherwise the query merely spans a
            // separator, which is weaker evidence than a hit that respects word boundaries:
            // `tabs` names the word in `Sidebar tabs`, not `Tab s|trip`.
            let tier = if query_folded.len() == compact_len {
                MatchTier::Exact
            } else {
                MatchTier::Substring
            };
            let quality = (query_folded.len() as f64 / compact_len as f64)
                * if start == 0 { 1.0 } else { 0.5 };
            return Some(FieldMatch {
                tier,
                quality,
                hits,
            });
        }

        if role.allow_word_prefix_and_fuzzy()
            && let Some((score, hits)) = fuzzy_field_hits(haystack, matcher)
        {
            let quality = fuzzy_quality(score, &hits, query_folded.len(), &hay_folded);
            if quality >= FUZZY_QUALITY_THRESHOLD {
                return Some(FieldMatch {
                    tier: MatchTier::Fuzzy,
                    quality,
                    hits,
                });
            }
        }

        None
    }

    /// Best field-total across label and aliases: aliases are never
    /// rendered, so they only compete for the score via `max()` and never
    /// contribute their own hits. Label hits receive [`LABEL_MATCH_BONUS`] so
    /// any visible-label match outranks a synonym-only alias hit.
    fn best_primary_total(
        item: &Fields<'_>,
        query: &str,
        case_matching: CaseMatching,
        matcher: &mut Matcher,
        label_match: &Option<FieldMatch>,
    ) -> Option<f64> {
        if let Some(m) = label_match {
            return Some(field_total(m.tier, m.quality, FieldRole::Label) + LABEL_MATCH_BONUS);
        }
        let mut best_alias = None;
        for alias in item.aliases {
            if let Some(m) = classify_field(
                alias.as_ref(),
                query,
                case_matching,
                FieldRole::Alias,
                matcher,
            ) {
                let total = field_total(m.tier, m.quality, FieldRole::Alias);
                if best_alias.is_none_or(|cur| total > cur) {
                    best_alias = Some(total);
                }
            }
        }
        best_alias
    }

    fn match_terms_across_fields(
        item: &Fields<'_>,
        terms: &mut [(&str, Matcher)],
        case_matching: CaseMatching,
    ) -> Option<DistributedMatch> {
        if terms.len() < 2 {
            return None;
        }
        let mut score = 0.0;
        let term_count = terms.len();
        let mut label_hits = Vec::new();
        let mut description_hits = Vec::new();
        let mut hint_hits = Vec::new();

        for (term, matcher) in terms {
            let label_match =
                classify_field(item.label, term, case_matching, FieldRole::Label, matcher);
            let best_primary = best_primary_total(item, term, case_matching, matcher, &label_match);
            let description_match = item.description.and_then(|description| {
                classify_field(
                    description,
                    term,
                    case_matching,
                    FieldRole::Description,
                    matcher,
                )
            });
            let description_total = description_match
                .as_ref()
                .map(|m| field_total(m.tier, m.quality, FieldRole::Description));
            let hint_match = item.right.and_then(|hint| {
                classify_field(hint, term, case_matching, FieldRole::Hint, matcher)
            });
            let hint_total = hint_match
                .as_ref()
                .map(|m| field_total(m.tier, m.quality, FieldRole::Hint));

            let term_score = [best_primary, description_total, hint_total]
                .into_iter()
                .flatten()
                .reduce(f64::max)?;
            score += term_score;

            if let Some(field_match) = label_match {
                label_hits.extend(field_match.hits);
            }
            if let Some(field_match) = description_match {
                description_hits.extend(field_match.hits);
            }
            if let Some(field_match) = hint_match {
                hint_hits.extend(field_match.hits);
            }
        }

        // Keep distributed matches on the same tier scale as whole-query matches. Summing lets
        // several weaker term matches outrank an exact phrase solely because the query has spaces.
        score /= term_count as f64;

        label_hits.sort_unstable();
        label_hits.dedup();
        description_hits.sort_unstable();
        description_hits.dedup();
        hint_hits.sort_unstable();
        hint_hits.dedup();

        Some(DistributedMatch {
            score,
            label_hits,
            description_hits,
            description_right_hits: hint_hits,
        })
    }

    pub(super) fn match_items_hybrid(
        items: &[impl Searchable],
        query: &str,
        case_matching: CaseMatching,
    ) -> Vec<SearchResult> {
        let compile =
            |text: &str| Matcher::new(text, MatchMode::Fuzzy, case_matching, Normalization::Never);
        let mut matcher = compile(query);
        let mut terms: Vec<_> = if query.contains(char::is_whitespace) {
            query
                .split_whitespace()
                .map(|term| (term, compile(term)))
                .collect()
        } else {
            Vec::new()
        };

        let mut results = Vec::new();
        for (index, entry) in items.iter().enumerate() {
            let item = &entry.fields();
            let label_match = classify_field(
                item.label,
                query,
                case_matching,
                FieldRole::Label,
                &mut matcher,
            );
            let best_primary =
                best_primary_total(item, query, case_matching, &mut matcher, &label_match);

            let desc_match = item.description.and_then(|desc| {
                classify_field(
                    desc,
                    query,
                    case_matching,
                    FieldRole::Description,
                    &mut matcher,
                )
            });
            let desc_total = desc_match
                .as_ref()
                .map(|m| field_total(m.tier, m.quality, FieldRole::Description));

            let hint_match = item.right.and_then(|hint| {
                classify_field(hint, query, case_matching, FieldRole::Hint, &mut matcher)
            });
            let hint_total = hint_match
                .as_ref()
                .map(|m| field_total(m.tier, m.quality, FieldRole::Hint));

            let overall = [best_primary, desc_total, hint_total]
                .into_iter()
                .flatten()
                .reduce(f64::max);

            if let Some(score) = overall {
                results.push(SearchResult {
                    item_index: index,
                    score: score.round().clamp(0.0, u32::MAX as f64) as u32,
                    label_hits: label_match.map(|m| m.hits).unwrap_or_default(),
                    description_hits: desc_match.map(|m| m.hits).unwrap_or_default(),
                    description_right_hits: hint_match.map(|m| m.hits).unwrap_or_default(),
                });
            } else if let Some(distributed_match) =
                match_terms_across_fields(item, &mut terms, case_matching)
            {
                results.push(SearchResult {
                    item_index: index,
                    score: distributed_match.score.round().clamp(0.0, u32::MAX as f64) as u32,
                    label_hits: distributed_match.label_hits,
                    description_hits: distributed_match.description_hits,
                    description_right_hits: distributed_match.description_right_hits,
                });
            }
        }

        results.sort_by(|a, b| b.score.cmp(&a.score).then(a.item_index.cmp(&b.item_index)));
        results
    }
}

#[cfg(test)]
mod tests {
    use crate::utils::matcher::{CaseMatching, Normalization};

    use super::{SearchEntry, SearchItem, SearchMatchMode, all_item_results, match_items};
    use crate::widgets::search_palette::ItemDescription;

    fn entries(labels: &[&str]) -> Vec<SearchEntry> {
        let items: Vec<SearchItem<usize>> = labels
            .iter()
            .enumerate()
            .map(|(i, label)| SearchItem::new(*label, i))
            .collect();
        super::build_search_entries(&items)
    }

    fn hybrid_match(labels: &[&str], query: &str) -> Vec<super::SearchResult> {
        match_items(
            &entries(labels),
            query,
            SearchMatchMode::Hybrid,
            CaseMatching::Smart,
            Normalization::Smart,
        )
    }

    #[test]
    fn all_item_results_preserves_item_order_with_empty_hits() {
        let results = all_item_results(3);

        assert_eq!(results.len(), 3);
        assert_eq!(results[0].item_index, 0);
        assert_eq!(results[1].item_index, 1);
        assert_eq!(results[2].item_index, 2);
        assert!(results.iter().all(|result| result.score == 0));
        assert!(results.iter().all(|result| result.label_hits.is_empty()));
        assert!(
            results
                .iter()
                .all(|result| result.description_hits.is_empty())
        );
        assert!(
            results
                .iter()
                .all(|result| result.description_right_hits.is_empty())
        );
    }

    #[test]
    fn hybrid_substring_ranks_above_fuzzy() {
        // "concatenate" contains "cat" as a contiguous substring; "cabinet"
        // only matches "cat" via scattered fuzzy characters (c-a...-t).
        let results = hybrid_match(&["concatenate", "cabinet"], "cat");

        assert_eq!(results.len(), 2, "both items should match: {results:?}");
        assert_eq!(
            results[0].item_index, 0,
            "substring match must rank first: {results:?}"
        );
        assert_eq!(results[1].item_index, 1);
    }

    #[test]
    fn hybrid_rejects_weak_sparse_fuzzy_matches() {
        // "layo" only reaches "Enable pane synchronization" through four
        // scattered characters spread across three different words - too
        // weak to be a useful match.
        let results = hybrid_match(&["Enable pane synchronization"], "layo");

        assert!(
            results.is_empty(),
            "weak scattered fuzzy match should be rejected: {results:?}"
        );
    }

    #[test]
    fn hybrid_keeps_abbreviation_fuzzy_matches() {
        // "prd" -> "production" is a tight, single-word, early-starting
        // abbreviation and should still match.
        let results = hybrid_match(&["production"], "prd");

        assert_eq!(
            results.len(),
            1,
            "abbreviation match should pass: {results:?}"
        );
        assert_eq!(results[0].item_index, 0);
    }

    #[test]
    fn hybrid_matches_contiguous_query_across_label_separators() {
        for query in ["switchmod", "switchmodel"] {
            let results = hybrid_match(&["Switch model"], query);

            assert_eq!(results.len(), 1, "{query} should match: {results:?}");
            assert_eq!(results[0].item_index, 0);
            assert_eq!(results[0].label_hits.len(), query.len());
        }
    }

    #[test]
    fn hybrid_whole_word_outranks_match_across_separator() {
        // `tabs` spans the separator in "Tab strip" but names a whole word in
        // "Sidebar tabs"; the word must win even though it is not the first.
        let results = hybrid_match(&["Tab strip", "Bigtabs", "Sidebar tabs"], "tabs");

        let order: Vec<_> = results.iter().map(|result| result.item_index).collect();
        assert_eq!(order, [2, 1, 0], "{results:?}");
    }

    #[test]
    fn unsearchable_right_description_does_not_match() {
        let footer = || ItemDescription::new().right("Settings · Display");
        let items = vec![
            SearchItem::new("Diffs", 0).description(footer()),
            SearchItem::new("Theme", 1).description(footer().right_searchable(false)),
            SearchItem::new("Settings", 2),
        ];
        let entries = super::build_search_entries(&items);
        let mut matched: Vec<_> = match_items(
            &entries,
            "settings",
            SearchMatchMode::Hybrid,
            CaseMatching::Smart,
            Normalization::Smart,
        )
        .into_iter()
        .map(|result| result.item_index)
        .collect();
        matched.sort_unstable();
        assert_eq!(matched, [0, 2]);
    }

    #[test]
    fn hybrid_matches_cannot_span_multiple_fields() {
        let items = vec![
            SearchItem::new("fooa", 0).description("bc"),
            SearchItem::new("other", 1),
        ];
        let entries = super::build_search_entries(&items);

        // "abc" is not present in the label ("fooa") nor the description
        // ("bc") alone; it must not match by combining characters across
        // both fields.
        let results = match_items(
            &entries,
            "abc",
            SearchMatchMode::Hybrid,
            CaseMatching::Smart,
            Normalization::Smart,
        );

        assert!(
            results.is_empty(),
            "fields must not combine into a single match: {results:?}"
        );
    }

    #[test]
    fn hybrid_matches_separate_terms_across_label_and_description() {
        let items = vec![
            SearchItem::new("GPT-5.6 Sol", 0).description("OpenAI"),
            SearchItem::new("GPT-4.1", 1).description("OpenAI"),
            SearchItem::new("Claude 4.6", 2).description("Anthropic"),
        ];
        let entries = super::build_search_entries(&items);

        let results = match_items(
            &entries,
            "openai 5.6",
            SearchMatchMode::Hybrid,
            CaseMatching::Smart,
            Normalization::Smart,
        );

        assert_eq!(results.len(), 1, "all terms must match: {results:?}");
        assert_eq!(results[0].item_index, 0);
        assert!(!results[0].label_hits.is_empty());
        assert!(!results[0].description_hits.is_empty());
    }

    #[test]
    fn hybrid_exact_phrase_alias_outranks_distributed_terms() {
        let items = vec![
            SearchItem::new("Change appearance", 0).aliases(["focused background", "animations"]),
            SearchItem::new("Disable focus on hover", 1).aliases(["focus on hover"]),
        ];
        let entries = super::build_search_entries(&items);

        let results = match_items(
            &entries,
            "focus on",
            SearchMatchMode::Hybrid,
            CaseMatching::Smart,
            Normalization::Smart,
        );

        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0].item_index, 1,
            "exact phrase should win: {results:?}"
        );
    }

    #[test]
    fn hybrid_label_match_outranks_same_query_alias() {
        // Exact alias "border" on a titlebar row must not beat a real label hit
        // on "Border mode" / "Focused pane border".
        let items = vec![
            SearchItem::new("Titlebar layout", 0).aliases(["border"]),
            SearchItem::new("Border mode", 1),
            SearchItem::new("Focused pane border", 2),
        ];
        let entries = super::build_search_entries(&items);

        let results = match_items(
            &entries,
            "border",
            SearchMatchMode::Hybrid,
            CaseMatching::Smart,
            Normalization::Smart,
        );

        assert_eq!(results.len(), 3, "{results:?}");
        assert_eq!(
            results[0].item_index, 1,
            "label prefix must outrank exact alias: {results:?}"
        );
        assert_eq!(
            results[1].item_index, 2,
            "label word-prefix must outrank exact alias: {results:?}"
        );
        assert_eq!(results[2].item_index, 0);
    }

    #[test]
    fn hybrid_prefix_ranks_above_inner_substring() {
        // "logger" starts with "log" (prefix); "catalog" only contains "log"
        // as an inner substring.
        let results = hybrid_match(&["logger", "catalog"], "log");

        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0].item_index, 0,
            "prefix match must rank above inner substring: {results:?}"
        );
        assert_eq!(results[1].item_index, 1);
    }

    #[test]
    fn hybrid_empty_query_preserves_original_order() {
        let results = hybrid_match(&["zebra", "apple", "mango"], "");

        assert_eq!(
            results.iter().map(|r| r.item_index).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert!(results.iter().all(|r| r.score == 0));
    }
}
