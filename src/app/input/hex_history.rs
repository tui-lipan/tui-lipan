use std::collections::VecDeque;

use crate::{HexAreaCursorEvent, HexAreaDeltaEvent, HexAreaEditEvent, HexAreaEditKind, HexBuffer};

struct Record {
    edit: HexAreaEditEvent,
    before: HexAreaCursorEvent,
    after: HexAreaCursorEvent,
}

#[derive(Default)]
pub(crate) struct HexHistory {
    // Only the expected live version is needed to detect external replacements.
    current: HexBuffer,
    records: VecDeque<Record>,
    applied: usize,
    limit: usize,
    contiguous: bool,
}

impl HexHistory {
    /// Returns true if an external replacement invalidated pending input.
    pub(crate) fn sync_from(&mut self, bytes: &HexBuffer, budget: usize, contiguous: bool) -> bool {
        self.contiguous = contiguous;
        let changed = self.current != *bytes;
        if changed {
            self.current = bytes.clone();
            self.records.clear();
            self.applied = 0;
        }
        let limit = budget / size_of::<Record>();
        if limit < self.limit {
            // Keep the nearest undo steps, then the reachable redo prefix.
            let drop = self.applied.saturating_sub(limit);
            self.records.drain(..drop);
            self.applied -= drop;
            self.records.truncate(limit);
            self.records.shrink_to_fit();
        }
        self.limit = limit;
        changed
    }

    pub(crate) fn apply_change(
        &mut self,
        edit: HexAreaEditEvent,
        before: HexAreaCursorEvent,
        after: HexAreaCursorEvent,
    ) -> HexAreaDeltaEvent {
        self.records.truncate(self.applied);
        if self.limit > 0 {
            if self.records.len() == self.limit {
                self.records.pop_front();
            } else if self.records.len() == self.records.capacity() {
                // Geometric growth, capped even for budgets smaller than the
                // deque's default first allocation.
                let extra = self
                    .records
                    .len()
                    .max(1)
                    .min(self.limit - self.records.len());
                self.records.reserve_exact(extra);
            }
            self.records.push_back(Record {
                edit,
                before,
                after,
            });
            self.applied = self.records.len();
        }
        self.apply(edit, after)
    }

    pub(crate) fn undo(&mut self) -> Option<HexAreaDeltaEvent> {
        self.applied = self.applied.checked_sub(1)?;
        let record = &self.records[self.applied];
        let edit = HexAreaEditEvent {
            index: record.edit.index,
            before: record.edit.after,
            after: record.edit.before,
            kind: match record.edit.kind {
                HexAreaEditKind::Insert => HexAreaEditKind::Delete,
                HexAreaEditKind::Delete => HexAreaEditKind::Insert,
                HexAreaEditKind::Replace => HexAreaEditKind::Replace,
            },
        };
        Some(self.apply(edit, record.before))
    }

    pub(crate) fn redo(&mut self) -> Option<HexAreaDeltaEvent> {
        let record = self.records.get(self.applied)?;
        self.applied += 1;
        Some(self.apply(record.edit, record.after))
    }

    fn apply(&mut self, edit: HexAreaEditEvent, position: HexAreaCursorEvent) -> HexAreaDeltaEvent {
        self.current = self.current.edited(edit, self.contiguous);
        HexAreaDeltaEvent {
            edit,
            buffer: self.current.clone(),
            cursor: position.cursor,
            anchor: position.anchor,
        }
    }

    pub(crate) fn accept_snapshot(&mut self, bytes: std::sync::Arc<[u8]>) {
        self.current = HexBuffer::new(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_evicts_whole_steps_and_external_changes_invalidate_replay() {
        let mut history = HexHistory::default();
        let mut bytes = HexBuffer::new([0u8]);
        let cursor = HexAreaCursorEvent {
            cursor: 0,
            anchor: None,
        };
        let budget = 3 * size_of::<Record>() - 1;
        for after in 1..=4 {
            history.sync_from(&bytes, budget, false);
            bytes = history
                .apply_change(
                    HexAreaEditEvent {
                        index: 0,
                        kind: HexAreaEditKind::Replace,
                        before: Some(after - 1),
                        after: Some(after),
                    },
                    cursor,
                    cursor,
                )
                .buffer;
        }
        assert_eq!(history.undo().unwrap().buffer.get(0), Some(&3));
        bytes = history.undo().unwrap().buffer;
        assert_eq!(bytes.get(0), Some(&2));
        assert!(history.undo().is_none());
        history.sync_from(&bytes, size_of::<Record>(), false);
        assert_eq!(history.redo().unwrap().buffer.get(0), Some(&3));
        assert!(history.redo().is_none());
        history.sync_from(&HexBuffer::new([9u8]), budget, false);
        assert!(history.undo().is_none());
        assert!(history.redo().is_none());
    }
}
