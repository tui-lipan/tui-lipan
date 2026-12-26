use std::sync::Arc;

use super::TextEditor;
use crate::text::buffer::TextBufferCore;
use crate::text::edit::{TextEditEvent, TextEditKind};
use crate::utils::text::{clamp_cursor, next_char_boundary, prev_char_boundary};

pub(crate) type Secondary = Option<Arc<Vec<usize>>>;

impl TextEditor {
    /// Set extra insertion points by byte offset. Values clamp to UTF-8 boundaries.
    /// Duplicates and the primary cursor are ignored. Adding cursors clears selection.
    pub fn set_secondary_cursors(&mut self, offsets: impl IntoIterator<Item = usize>) {
        let mut offsets: Vec<_> = offsets
            .into_iter()
            .map(|pos| clamp_cursor(self.text(), pos))
            .filter(|&pos| pos != self.cursor())
            .collect();
        offsets.sort_unstable();
        offsets.dedup();
        self.core.secondary = (!offsets.is_empty()).then(|| Arc::new(offsets));
        if self.core.secondary.is_some() {
            self.core.anchor = None;
        }
    }

    /// Sorted, distinct UTF-8 offsets for the extra insertion points.
    pub fn secondary_cursors(&self) -> &[usize] {
        self.core.secondary.as_deref().map_or(&[], Vec::as_slice)
    }

    /// Keep only the primary cursor. Returns whether any cursors were removed.
    pub fn clear_secondary_cursors(&mut self) -> bool {
        self.core.secondary.take().is_some()
    }
}

// Store just the changed characters and their offsets for history. A pair
// of cursors at opposite ends of a file must not pin the file per keystroke.
#[derive(Debug)]
pub(crate) struct MultiEdit {
    points: Vec<Point>,
    inserted: String,
    primary: usize,
}

#[derive(Debug)]
struct Point {
    before: usize,
    after: usize,
    deleted: Option<char>,
    cursor: usize,
}

impl MultiEdit {
    fn new(core: &TextBufferCore, secondary: &[usize], inserted: &str, kind: TextEditKind) -> Self {
        let primary = secondary.partition_point(|&c| c < core.cursor);
        let cursors = secondary[..primary]
            .iter()
            .copied()
            .chain(std::iter::once(core.cursor))
            .chain(secondary[primary..].iter().copied());
        let mut removed = 0;
        let points = cursors
            .enumerate()
            .map(|(i, cursor)| {
                let (before, end) = match kind {
                    TextEditKind::DeleteBackspace => {
                        (prev_char_boundary(&core.text, cursor), cursor)
                    }
                    TextEditKind::DeleteForward => (cursor, next_char_boundary(&core.text, cursor)),
                    _ => (cursor, cursor),
                };
                let after = before - removed + i * inserted.len();
                removed += end - before;
                Point {
                    before,
                    after,
                    deleted: core.text[before..end].chars().next(),
                    cursor,
                }
            })
            .collect();
        Self {
            points,
            inserted: inserted.to_owned(),
            primary,
        }
    }

    /// Rewrite the affected span in one pass, including coincident points
    /// after adjacent deletions. The public edit remains one replacement.
    pub(crate) fn replay(&self, core: &mut TextBufferCore, undo: bool, emit: bool) {
        let start = self.points[0].before;
        let mut from = start;
        let mut value = String::new();
        let mut cursors = Vec::with_capacity(self.points.len());
        for point in &self.points {
            if undo {
                value.push_str(&core.text[from..point.after]);
                if let Some(ch) = point.deleted {
                    value.push(ch);
                }
                from = point.after + self.inserted.len();
                cursors.push(point.cursor);
            } else {
                value.push_str(&core.text[from..point.before]);
                value.push_str(&self.inserted);
                from = point.before + point.deleted.map_or(0, char::len_utf8);
                cursors.push(point.after + self.inserted.len());
            }
        }
        let cursor = cursors[self.primary];
        cursors.retain(|&c| c != cursor);
        cursors.dedup();
        core.secondary = (!cursors.is_empty()).then(|| Arc::new(cursors));
        core.last_edit = emit.then(|| TextEditEvent {
            start,
            deleted: Arc::from(&core.text[start..from]),
            inserted: Arc::from(value.as_str()),
            cursor_before: core.cursor,
            cursor_after: cursor,
            anchor_before: None,
            anchor_after: None,
            kind: TextEditKind::Replace,
        });
        core.text.replace_range(start..from, &value);
        core.cursor = cursor;
        core.anchor = None;
        core.last_restored_metadata = None;
    }
}

impl TextBufferCore {
    pub(crate) fn edit_cursors(&mut self, text: &str, kind: TextEditKind) -> bool {
        let Some(secondary) = &self.secondary else {
            return false;
        };
        let edit = MultiEdit::new(self, secondary, text, kind);
        if text.is_empty() && edit.points.iter().all(|p| p.deleted.is_none()) {
            return false;
        }
        edit.replay(self, false, true);
        self.history.record_multi(edit);
        true
    }
}
