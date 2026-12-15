#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![doc = include_str!("../README.md")]
mod fuzzy;
mod index;
mod typo;
mod unicode;

pub use index::{PreparedText, SearchIndex, SearchMatch};
use unicode::{Scratch, strip_accent};

/// Case sensitivity of search terms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CaseMatching {
    /// Match case only for terms containing uppercase letters.
    #[default]
    Smart,
    /// Compare letters without regard to case.
    Ignore,
    /// Require the case of each letter to match.
    Respect,
}

/// Accent handling for fuzzy search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Normalization {
    /// A plain term can match common Latin and Greek accents. Explicit accents are significant.
    #[default]
    Smart,
    /// Keep accents significant even for plain terms.
    Never,
}

/// How a query term matches a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MatchMode {
    /// Fuzzy matching (default).
    #[default]
    Fuzzy,
    /// Substring matching.
    Substring,
    /// Exact matching.
    Exact,
}

impl MatchMode {
    /// Return a short human-readable label for UI controls.
    pub fn label(self) -> &'static str {
        match self {
            MatchMode::Fuzzy => "Mode: FUZZY",
            MatchMode::Substring => "Mode: SUBSTRING",
            MatchMode::Exact => "Mode: EXACT",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Fuzzy,
    Substring,
    Prefix,
    Suffix,
    Exact,
}

struct Term {
    text: String,
    chars: Vec<char>,
    kind: Kind,
    negative: bool,
    ignore_case: bool,
    normalize: bool,
    typo: bool,
}

impl Term {
    fn compile(
        mut text: &str,
        mode: Option<MatchMode>,
        case: CaseMatching,
        norm: Normalization,
    ) -> Option<Self> {
        let mut negative = false;
        let kind = match mode {
            Some(MatchMode::Fuzzy) => Kind::Fuzzy,
            Some(MatchMode::Substring) => Kind::Substring,
            Some(MatchMode::Exact) => Kind::Exact,
            None => {
                // Only the file explorer interprets operators. An exclusion
                // defaults to a substring so a loose subsequence cannot hide a file.
                negative = text.starts_with('!');
                if negative {
                    text = &text[1..];
                }
                let prefix = text.starts_with('^');
                let literal = text.starts_with('\'');
                if prefix || literal {
                    text = &text[1..];
                } else if let Some(rest) = text.strip_prefix('\\')
                    && rest.starts_with(['!', '^', '\''])
                {
                    text = rest;
                }
                let suffix = text.ends_with('$') && !text.ends_with("\\$");
                if suffix {
                    text = &text[..text.len() - 1];
                }
                match (prefix, suffix) {
                    (true, true) => Kind::Exact,
                    (true, false) => Kind::Prefix,
                    (false, true) => Kind::Suffix,
                    _ if literal || negative => Kind::Substring,
                    _ => Kind::Fuzzy,
                }
            }
        };
        if text.is_empty() {
            return None;
        }
        let ignore_case = match case {
            CaseMatching::Ignore => true,
            CaseMatching::Respect => false,
            CaseMatching::Smart => !text.chars().any(char::is_uppercase),
        };
        let mut text = text.replace("\\ ", " ");
        if mode.is_none() && text.ends_with("\\$") {
            text.remove(text.len() - 2);
        }
        let normalize = norm == Normalization::Smart
            && !text
                .chars()
                .any(|c| strip_accent(c) != c || unicode::is_accent(c));
        let chars = if text.is_ascii() {
            if ignore_case {
                text.make_ascii_lowercase();
            }
            text.chars().collect()
        } else {
            let mut query = Scratch::default();
            query.fold(&text, ignore_case, normalize);
            text = query.chars.iter().collect();
            query.chars
        };
        Some(Self {
            text,
            chars,
            kind,
            negative,
            ignore_case,
            normalize,
            typo: false,
        })
    }

    // A UTF-8 string has exactly one byte per scalar only for ASCII.
    fn ascii(&self) -> bool {
        self.text.len() == self.chars.len()
    }

    fn indices(&self, field: &str, scratch: &mut Scratch, hits: &mut Vec<u32>) -> Option<u32> {
        let (field, offset) = match self.kind {
            Kind::Exact | Kind::Prefix => {
                let trimmed = field.trim_start();
                let offset = field[..field.len() - trimmed.len()].chars().count();
                (trimmed, offset)
            }
            _ => (field, 0),
        };
        let field = if matches!(self.kind, Kind::Suffix | Kind::Exact) {
            field.trim_end()
        } else {
            field
        };
        let old_len = hits.len();
        let score = if field.is_ascii() && (!self.typo || self.ascii()) {
            if !self.ascii() {
                return None;
            }
            self.measure(field.as_bytes(), self.text.as_bytes(), hits, &[])?
        } else {
            scratch.prepare(field, self);
            let score = self.measure(&scratch.chars, &self.chars, hits, &scratch.initials)?;
            scratch.remap(&mut hits[old_len..]);
            score
        };
        if offset != 0 {
            for i in &mut hits[old_len..] {
                *i += offset as u32;
            }
        }
        Some(score)
    }

    fn measure<T: fuzzy::Unit>(
        &self,
        hay: &[T],
        needle: &[T],
        hits: &mut Vec<u32>,
        initials: &[u64],
    ) -> Option<u32> {
        let start = match self.kind {
            Kind::Fuzzy => {
                if let Some(score) =
                    fuzzy::scan_prepared(hay, needle, self.ignore_case, Some(hits), None, initials)
                        .map(|pair| pair.0)
                {
                    return Some(score);
                }
                return if self.typo {
                    typo::find(hay, needle, self.ignore_case, hits)
                } else {
                    None
                };
            }
            Kind::Substring => fuzzy::substring(hay, needle, self.ignore_case)?,
            kind => {
                let extra = hay.len().checked_sub(needle.len())?;
                if kind == Kind::Exact && extra != 0 {
                    return None;
                }
                let start = if kind == Kind::Suffix { extra } else { 0 };
                if !hay[start..]
                    .iter()
                    .zip(needle)
                    .all(|(&c, &n)| c.folded(self.ignore_case) == n)
                {
                    return None;
                }
                start
            }
        };
        hits.extend((start..start + needle.len()).map(|i| i as u32));
        Some(
            (needle.len() as u32)
                .saturating_mul(26)
                .saturating_add(if start == 0 { 10 } else { 0 }),
        )
    }
}

/// A compiled query with reusable scratch space for scoring many fields.
pub struct Matcher {
    terms: Vec<Term>,
    required: u64,
    scratch: Scratch,
}

impl Matcher {
    /// Compile a fuzzy query with smart case matching and accent folding.
    pub fn fuzzy(query: &str) -> Self {
        Self::new(
            query,
            MatchMode::Fuzzy,
            CaseMatching::Smart,
            Normalization::Smart,
        )
    }

    /// Compile space-separated terms using the same mode for every term.
    pub fn new(query: &str, mode: MatchMode, case: CaseMatching, norm: Normalization) -> Self {
        Self::compile(query, Some(mode), case, norm)
    }

    /// Parse explorer operators for prefix, suffix, literal and excluded terms.
    pub fn explorer(query: &str) -> Self {
        Self::compile(query, None, CaseMatching::Smart, Normalization::Smart)
    }

    fn compile(
        query: &str,
        mode: Option<MatchMode>,
        case: CaseMatching,
        norm: Normalization,
    ) -> Self {
        let mut start = 0;
        let mut terms = Vec::new();
        for end in query
            .match_indices(' ')
            .map(|(i, _)| i)
            .chain([query.len()])
        {
            if end != query.len() && query[..end].ends_with('\\') {
                continue;
            }
            if let Some(term) = Term::compile(&query[start..end], mode, case, norm) {
                terms.push(term);
            }
            start = end + 1;
        }
        Self {
            required: index::required(&terms),
            terms,
            scratch: Scratch::default(),
        }
    }

    /// Allow a single typo in positive fuzzy terms of 4–64 folded characters.
    ///
    /// Off by default. Ordinary subsequences always win, including when a
    /// letter was omitted. Otherwise a contiguous span can match after a
    /// substitution, an adjacent transposition or removing one extra query
    /// letter. Each space-separated term has its own one-edit budget.
    #[must_use]
    pub fn typo_tolerance(mut self, enabled: bool) -> Self {
        for term in &mut self.terms {
            term.typo = enabled
                && term.kind == Kind::Fuzzy
                && !term.negative
                && typo::LENGTHS.contains(&term.chars.len());
        }
        self.required = index::required(&self.terms);
        self
    }

    /// Score and detect contiguous runs. For a single ASCII term the
    /// scorer already knows the span and can omit the highlight buffer.
    #[inline]
    pub fn score(&mut self, field: &str, hits: &mut Vec<u32>) -> Option<(u32, bool)> {
        if let [term] = self.terms.as_slice()
            && term.kind == Kind::Fuzzy
            && !term.negative
            && !term.typo
            && field.is_ascii()
        {
            if !term.ascii() {
                return None;
            }
            return fuzzy::scan(
                field.as_bytes(),
                term.text.as_bytes(),
                term.ignore_case,
                None,
            );
        }
        let score = self.indices(field, hits)?;
        Some((score, contiguous(field, hits)))
    }

    /// Replace the previous field's highlights. Failed conjunctions must not
    /// leave partial highlights on rows that match through another field.
    pub fn indices(&mut self, field: &str, hits: &mut Vec<u32>) -> Option<u32> {
        hits.clear();
        let mut total = 0u32;
        for term in &self.terms {
            match (term.negative, term.indices(field, &mut self.scratch, hits)) {
                (true, None) => {}
                (false, Some(score)) => total = total.saturating_add(score),
                _ => {
                    hits.clear();
                    return None;
                }
            }
        }
        if self.terms.len() > 1 {
            hits.sort_unstable();
        }
        // Expansions can map adjacent hits back to a single scalar.
        if self.terms.len() > 1 || !self.scratch.positions.is_empty() {
            hits.dedup();
        }
        Some(total)
    }
}

/// Whether sorted, unique source positions form a run of at least two
/// characters. Combining accents between adjacent hits do not break a run.
pub fn contiguous(field: &str, hits: &[u32]) -> bool {
    if hits.len() < 2 {
        return false;
    }
    if hits[hits.len() - 1].checked_sub(hits[0]) == Some(hits.len() as u32 - 1) {
        return true;
    }
    if field.is_ascii() {
        return false;
    }
    let mut chars = field.chars().skip(hits[0] as usize);
    for pair in hits.windows(2) {
        if pair[1] <= pair[0] || chars.next().is_none() {
            return false;
        }
        for _ in pair[0] + 1..pair[1] {
            if !chars.next().is_some_and(unicode::is_accent) {
                return false;
            }
        }
    }
    chars.next().is_some()
}

#[cfg(test)]
mod tests {
    #[test]
    fn unicode_labels_keep_initials_and_combining_marks_do_not_break_runs() {
        let mut matcher = super::Matcher::fuzzy("bar");
        let mut hits = vec![];
        for prefix in ["", &"猫".repeat(70)] {
            let initial = format!("{prefix}FooBar猫");
            let inside = format!("{prefix}Foobar猫");
            let score = matcher.score(&initial, &mut hits).unwrap();
            assert!(score.0 > matcher.score(&inside, &mut hits).unwrap().0);
            let field = super::PreparedText::new(initial);
            assert_eq!(matcher.score_prepared(&field, &mut hits), Some(score));
        }
        let mut matcher = super::Matcher::fuzzy("cafet");
        let composed = matcher.score("Cafétéria", &mut hits).unwrap();
        assert!(composed.1);
        assert_eq!(matcher.score("Cafe\u{301}téria", &mut hits), Some(composed));
        assert!(!matcher.score("Cafe t", &mut hits).unwrap().1);
    }
    use super::{CaseMatching, MatchMode, Matcher, Normalization};

    #[test]
    fn exact_phrase_keeps_offsets_through_whitespace_and_combining_marks() {
        let mut matcher = Matcher::new(
            r"cafe\ noir",
            MatchMode::Exact,
            CaseMatching::Ignore,
            Normalization::Smart,
        );
        let mut hits = vec![];
        assert!(matcher.indices("  CAFE\u{301} noir ", &mut hits).is_some());
        assert_eq!(hits, [2, 3, 4, 5, 7, 8, 9, 10, 11]);
        assert!(matcher.indices("Café noir!", &mut hits).is_none());
        assert!(hits.is_empty());
    }

    #[test]
    fn smart_accent_folding_is_directional_and_optional() {
        for (query, text, norm, expected) in [
            ("cafe", "Café", Normalization::Smart, true),
            ("café", "Cafe", Normalization::Smart, false),
            ("cafe", "Café", Normalization::Never, false),
            ("café", "CAFÉ", Normalization::Never, true),
            ("cafe", "👩‍💻 Café", Normalization::Smart, true),
        ] {
            let mut matcher = Matcher::new(query, MatchMode::Substring, CaseMatching::Smart, norm);
            let mut hits = vec![];
            assert_eq!(
                matcher.indices(text, &mut hits).is_some(),
                expected,
                "{query} in {text}"
            );
            if expected {
                assert_eq!(hits.last().copied(), Some(text.chars().count() as u32 - 1));
            }
        }
    }

    #[test]
    fn failed_terms_leave_no_highlights_and_overlapping_terms_share_hits() {
        let mut matcher = Matcher::new(
            "bar foo oo",
            MatchMode::Fuzzy,
            CaseMatching::Smart,
            Normalization::Smart,
        );
        let mut hits = vec![];
        assert!(matcher.indices("foo bar", &mut hits).is_some());
        assert_eq!(hits, [0, 1, 2, 4, 5, 6]);
        assert!(matcher.indices("bar", &mut hits).is_none());
        assert!(hits.is_empty());
    }
}
