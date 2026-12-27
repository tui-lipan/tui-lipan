use std::sync::Arc;

use super::TextEditor;
use crate::text::buffer::TextBufferCore;
use crate::text::edit::{TextEditEvent, TextEditKind};
use crate::utils::text::{clamp_cursor, next_char_boundary, prev_char_boundary};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaretMotion {
    Horizontal,
    Vertical,
    VisualEdge,
}

pub(crate) type Secondary = Option<Arc<CursorSet>>;

/// Keep the public slice of caret offsets contiguous. Ranges are sorted in the same order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CursorSet {
    pub(crate) offsets: Vec<usize>,
    pub(crate) ranges: Vec<(usize, usize)>,
    navigation: Vec<(Option<usize>, bool)>,
}

#[derive(Clone, Copy, Debug)]
struct Caret {
    cursor: usize,
    anchor: usize,
    column: Option<usize>,
    at_wrap_end: bool,
    primary: bool,
}

impl Caret {
    fn range(self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }
    fn anchor(self) -> Option<usize> {
        (self.cursor != self.anchor).then_some(self.anchor)
    }
}

impl CursorSet {
    fn new(points: impl Iterator<Item = Caret>) -> Secondary {
        let mut set = Self::default();
        for point in points {
            set.offsets.push(point.cursor);
            set.ranges.push(point.range());
            set.navigation.push((point.column, point.at_wrap_end));
        }
        (!set.offsets.is_empty()).then(|| Arc::new(set))
    }

    fn carets(&self) -> impl Iterator<Item = Caret> + '_ {
        self.offsets
            .iter()
            .zip(&self.ranges)
            .zip(&self.navigation)
            .map(|((&cursor, &(start, end)), &(column, at_wrap_end))| Caret {
                cursor,
                anchor: if cursor == start { end } else { start },
                column,
                at_wrap_end,
                primary: false,
            })
    }

    // A caller may override the primary selection on a bound TextArea.
    pub(crate) fn compatible(&self, text: &str, cursor: usize, anchor: Option<usize>) -> bool {
        let primary = Caret {
            cursor,
            anchor: anchor.unwrap_or(cursor),
            column: None,
            at_wrap_end: false,
            primary: true,
        };
        self.carets().all(|other| {
            text.is_char_boundary(other.cursor)
                && text.is_char_boundary(other.anchor)
                && !overlap(primary, other)
        })
    }
}

fn overlap(a: Caret, b: Caret) -> bool {
    let (a0, a1) = a.range();
    let (b0, b1) = b.range();
    let lo = a0.max(b0);
    let hi = a1.min(b1);
    lo < hi || (lo == hi && (a0 == a1 || b0 == b1 || a.cursor == b.cursor))
}

// These methods are also available on the single-line TextBufferCore.
macro_rules! horizontal_motions {
    ($($name:ident => $doc:literal),* $(,)?) => {
        $(
            #[doc = $doc]
            pub fn $name(&mut self) -> bool {
                self.move_carets(CaretMotion::Horizontal, |editor| editor.core.$name())
            }
        )*
    };
}

impl TextEditor {
    horizontal_motions!(
        move_left => "Move each caret left one character or collapse its selection to the start.",
        move_right => "Move each caret right one character or collapse its selection to the end.",
        select_left => "Extend each selection one character to the left.",
        select_right => "Extend each selection one character to the right.",
        move_word_left => "Move each caret to the previous word start and clear selections.",
        move_word_right => "Move each caret to the next word end and clear selections.",
        select_word_left => "Extend each selection to the previous word start.",
        select_word_right => "Extend each selection to the next word end.",
    );

    fn primary_caret(&self) -> Caret {
        Caret {
            cursor: self.cursor(),
            anchor: self.anchor().unwrap_or(self.cursor()),
            column: self.visual_nav_col,
            at_wrap_end: self.visual_row_end == Some(self.cursor()),
            primary: true,
        }
    }

    fn install_carets(&mut self, mut points: Vec<Caret>) {
        points.sort_unstable_by_key(|p| p.range());
        let mut merged: Vec<Caret> = Vec::with_capacity(points.len());
        for mut point in points {
            // A merge can reverse the active endpoint onto the previous
            // selection. Keep coalescing until all active offsets differ.
            while let Some(last) = merged.last().copied()
                && overlap(last, point)
            {
                merged.pop();
                let start = last.range().0;
                let end = last.range().1.max(point.range().1);
                if !point.primary {
                    point = last;
                }
                (point.cursor, point.anchor) = if point.cursor < point.anchor {
                    (start, end)
                } else {
                    (end, start)
                };
            }
            merged.push(point);
        }
        let primary = merged
            .iter()
            .find(|p| p.primary)
            .copied()
            .expect("primary caret is always included");
        self.core.cursor = primary.cursor;
        self.core.anchor = primary.anchor();
        self.visual_nav_col = primary.column;
        self.visual_row_end = primary.at_wrap_end.then_some(primary.cursor);
        self.core.secondary = CursorSet::new(merged.into_iter().filter(|p| !p.primary));
    }

    /// Set extra insertion points by byte offset. Adding cursors clears selection.
    pub fn set_secondary_cursors(&mut self, offsets: impl IntoIterator<Item = usize>) {
        let primary = self.cursor();
        let mut points = offsets
            .into_iter()
            .map(|pos| clamp_cursor(self.text(), pos))
            .filter(|&p| p != primary)
            .map(|cursor| Caret {
                cursor,
                anchor: cursor,
                column: None,
                at_wrap_end: false,
                primary: false,
            })
            .collect::<Vec<_>>();
        if points.is_empty() {
            self.clear_secondary_cursors();
            return;
        }
        self.core.anchor = None;
        points.push(self.primary_caret());
        self.install_carets(points);
    }

    /// Set extra (anchor, cursor) byte offsets. Endpoints clamp to UTF-8 boundaries.
    /// Overlapping ranges merge. A pair with equal offsets adds a caret.
    pub fn set_secondary_selections(
        &mut self,
        selections: impl IntoIterator<Item = (usize, usize)>,
    ) {
        let points = selections
            .into_iter()
            .map(|(anchor, cursor)| Caret {
                cursor: clamp_cursor(self.text(), cursor),
                anchor: clamp_cursor(self.text(), anchor),
                column: None,
                at_wrap_end: false,
                primary: false,
            })
            .chain([self.primary_caret()])
            .collect();
        self.install_carets(points);
    }

    /// Sorted, distinct UTF-8 offsets for the extra insertion points.
    pub fn secondary_cursors(&self) -> &[usize] {
        self.core.secondary.as_ref().map_or(&[], |set| &set.offsets)
    }

    /// Sorted half-open byte ranges, including empty ranges, paired with [Self::secondary_cursors].
    pub fn secondary_selections(&self) -> &[(usize, usize)] {
        self.core.secondary.as_ref().map_or(&[], |set| &set.ranges)
    }

    /// Keep only the primary cursor and its selection. Returns whether any cursors were removed.
    pub fn clear_secondary_cursors(&mut self) -> bool {
        self.core.secondary.take().is_some()
    }

    /// Select the word under the cursor, or add the next non-overlapping literal match
    /// of the primary selection. Wrap once and make the new match primary.
    pub fn select_next_occurrence(&mut self) -> bool {
        let Some((start, end)) = self.selection().filter(|(s, e)| s != e) else {
            let (start, end) =
                crate::app::input::text::word_at_byte(self.text(), self.cursor(), None);
            if start == end {
                return false;
            }
            let points = self
                .core
                .secondary
                .iter()
                .flat_map(|s| s.carets())
                .chain([Caret {
                    cursor: end,
                    anchor: start,
                    column: None,
                    at_wrap_end: false,
                    primary: true,
                }])
                .collect();
            self.install_carets(points);
            self.visual_row_end = None;
            return true;
        };
        let needle = &self.text()[start..end];
        let available = |candidate: &usize| {
            let ranges = self.secondary_selections();
            let index = ranges
                .partition_point(|&(lo, hi)| hi < *candidate || (hi == *candidate && lo != hi));
            ranges.get(index).is_none_or(|&(lo, hi)| {
                lo > *candidate + needle.len() || (lo == *candidate + needle.len() && lo != hi)
            })
        };
        let Some(next) = self.text()[end..]
            .match_indices(needle)
            .map(|(i, _)| end + i)
            .chain(self.text()[..start].match_indices(needle).map(|(i, _)| i))
            .find(available)
        else {
            return false;
        };
        let primary = Caret {
            anchor: next,
            cursor: next + needle.len(),
            column: None,
            at_wrap_end: false,
            primary: true,
        };
        let mut points = self
            .core
            .secondary
            .iter()
            .flat_map(|s| s.carets())
            .collect::<Vec<_>>();
        points.push(Caret {
            cursor: end,
            anchor: start,
            primary: false,
            column: None,
            at_wrap_end: false,
        });
        points.push(primary);
        self.install_carets(points);
        self.visual_row_end = None;
        true
    }

    /// Reuse the normal single-caret motion rules on each range without cloning the text.
    pub(crate) fn move_carets(
        &mut self,
        kind: CaretMotion,
        motion: impl Fn(&mut Self) -> bool,
    ) -> bool {
        let Some(set) = self.core.secondary.take() else {
            return motion(self);
        };
        self.move_multiple_carets(&set, kind, &motion)
    }

    // Share the loop across keyboard commands. Only multi-cursor movements
    // need the indirect call, and the callback can borrow visual line data.
    #[inline(never)]
    fn move_multiple_carets(
        &mut self,
        set: &CursorSet,
        kind: CaretMotion,
        motion: &dyn Fn(&mut Self) -> bool,
    ) -> bool {
        let primary = self.primary_caret();
        let mut moved = Vec::with_capacity(set.offsets.len() + 1);
        for caret in set.carets().chain([primary]) {
            self.core.cursor = caret.cursor;
            self.core.anchor = caret.anchor();
            self.visual_nav_col = caret.column;
            self.visual_row_end = caret.at_wrap_end.then_some(caret.cursor);
            motion(self);
            if kind != CaretMotion::VisualEdge {
                self.visual_row_end = None;
            }
            if kind != CaretMotion::Vertical {
                self.visual_nav_col = None;
            }
            moved.push(Caret {
                primary: caret.primary,
                ..self.primary_caret()
            });
        }
        self.install_carets(moved);
        self.cursor() != primary.cursor
            || self.anchor() != primary.anchor()
            || self.core.secondary.as_deref() != Some(set)
    }
}

// Store just the changed spans and their offsets for history. A pair of
// cursors at opposite ends of a file must not pin the file per keystroke.
#[derive(Debug)]
pub(crate) struct MultiEdit {
    points: Vec<Point>,
    inserted: String,
}

#[derive(Debug)]
struct Point {
    before: usize,
    after: usize,
    deleted: Box<str>,
    original: Caret,
}

impl MultiEdit {
    fn new(
        core: &TextBufferCore,
        secondary: &CursorSet,
        inserted: &str,
        kind: TextEditKind,
    ) -> Self {
        let primary = Caret {
            cursor: core.cursor,
            anchor: core.anchor.unwrap_or(core.cursor),
            column: None,
            at_wrap_end: false,
            primary: true,
        };
        let mut cursors = secondary.carets().collect::<Vec<_>>();
        cursors.insert(
            secondary.offsets.partition_point(|&c| c < core.cursor),
            primary,
        );
        let mut removed = 0;
        let points = cursors
            .into_iter()
            .enumerate()
            .map(|(i, original)| {
                let (mut before, mut end) = original.range();
                if before == end {
                    match kind {
                        TextEditKind::DeleteBackspace => {
                            before = prev_char_boundary(&core.text, before)
                        }
                        TextEditKind::DeleteForward => end = next_char_boundary(&core.text, end),
                        _ => {}
                    }
                }
                let after = before - removed + i * inserted.len();
                removed += end - before;
                Point {
                    before,
                    after,
                    deleted: core.text[before..end].into(),
                    original,
                }
            })
            .collect();
        Self {
            points,
            inserted: inserted.to_owned(),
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
                value.push_str(&point.deleted);
                from = point.after + self.inserted.len();
                cursors.push(point.original);
            } else {
                value.push_str(&core.text[from..point.before]);
                value.push_str(&self.inserted);
                from = point.before + point.deleted.len();
                let cursor = point.after + self.inserted.len();
                cursors.push(Caret {
                    cursor,
                    anchor: cursor,
                    primary: point.original.primary,
                    column: None,
                    at_wrap_end: false,
                });
            }
        }
        let primary = cursors
            .iter()
            .find(|c| c.primary)
            .copied()
            .expect("primary edit");
        let cursor = primary.cursor;
        cursors.retain(|c| c.cursor != cursor);
        cursors.dedup_by_key(|c| c.cursor);
        core.secondary = CursorSet::new(cursors.into_iter());
        core.last_edit = emit.then(|| TextEditEvent {
            start,
            deleted: Arc::from(&core.text[start..from]),
            inserted: Arc::from(value.as_str()),
            cursor_before: core.cursor,
            cursor_after: cursor,
            anchor_before: core.anchor,
            anchor_after: primary.anchor(),
            kind: TextEditKind::Replace,
        });
        core.text.replace_range(start..from, &value);
        core.cursor = cursor;
        core.anchor = primary.anchor();
        core.last_restored_metadata = None;
    }
}

impl TextBufferCore {
    pub(crate) fn edit_cursors(&mut self, text: &str, kind: TextEditKind) -> bool {
        let Some(secondary) = &self.secondary else {
            return false;
        };
        let edit = MultiEdit::new(self, secondary, text, kind);
        if text.is_empty() && edit.points.iter().all(|p| p.deleted.is_empty()) {
            return false;
        }
        edit.replay(self, false, true);
        self.history.record_multi(edit);
        true
    }
}
