use std::ops::Range;

use super::TextArea;

/// Disjoint, zero-based ranges including their visible header.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Folds(Vec<Range<usize>>);

impl Folds {
    pub(super) fn new(ranges: impl IntoIterator<Item = Range<usize>>) -> Self {
        let mut ranges: Vec<_> = ranges.into_iter().filter(|r| r.len() > 1).collect();
        ranges.sort_unstable_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && range.start < last.end
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        Self(merged)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn hides(&self, line: usize) -> bool {
        self.header(line).is_some()
    }

    pub(super) fn header(&self, line: usize) -> Option<usize> {
        self.0
            .get(self.0.partition_point(|r| r.end <= line))
            .filter(|r| r.start < line)
            .map(|r| r.start)
    }
}

impl TextArea {
    // A jump, horizontal movement or edit can take a caret into a folded
    // block. Reveal that block for as long as it contains a caret.
    pub(super) fn active_folds(&self) -> Folds {
        if self.folded_lines.is_empty() {
            return Folds::default();
        }
        let mut folds = self.folded_lines.clone();
        let mut from = 0;
        let mut line = 0;
        let mut cursors = self
            .bound_history
            .as_ref()
            .map_or_else(Vec::new, |h| h.secondary_cursors().to_vec());
        cursors.insert(cursors.partition_point(|&c| c < self.cursor), self.cursor);
        let mut cursors = cursors
            .into_iter()
            .map(|pos| {
                let end = pos.min(self.value.len());
                line += self.value.as_bytes()[from..end]
                    .iter()
                    .filter(|&&b| b == b'\n')
                    .count();
                from = end;
                line
            })
            .peekable();
        folds.0.retain(|range| {
            while cursors.next_if(|&line| line <= range.start).is_some() {}
            cursors.peek().is_none_or(|&line| line >= range.end)
        });
        folds
    }
}
