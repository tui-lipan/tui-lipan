use std::ops::Range;
use std::sync::Arc;

use crate::clipboard::ImageContent;
use crate::widgets::TextAreaSentinel;

/// Inline image and custom sentinel metadata attached to a [`TextEdit`] so undo and redo restore
/// the exact metadata for that history transition even when multiple history positions share
/// identical text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EditMetadata {
    // Replacing a sparse multi-cursor edit during sentinel remapping also
    // replaces the history entry which would normally restore these points.
    pub(crate) secondary_before: crate::text::editor::cursors::Secondary,
    pub(crate) secondary_after: crate::text::editor::cursors::Secondary,
    pub(crate) images_before: Option<Vec<ImageContent>>,
    pub(crate) images_after: Option<Vec<ImageContent>>,
    pub(crate) sentinels_before: Option<Vec<TextAreaSentinel>>,
    pub(crate) sentinels_after: Option<Vec<TextAreaSentinel>>,
}

/// Metadata produced when a [`TextEdit`] is applied or undone.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RestoredMetadata {
    pub(crate) history_replay: bool,
    pub(crate) images: Option<Vec<ImageContent>>,
    pub(crate) sentinels: Option<Vec<TextAreaSentinel>>,
}

/// The kind of text edit that occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEditKind {
    /// Inserted text at the cursor.
    Insert,
    /// Deleted text using backspace.
    DeleteBackspace,
    /// Deleted text using forward delete.
    DeleteForward,
    /// Replaced a selection or range with new text.
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InsertGroup {
    Whitespace,
    NonWhitespace,
}

fn insert_group_for_char(ch: char) -> Option<InsertGroup> {
    if ch == '\n' || ch == '\r' {
        return None;
    }
    if ch.is_whitespace() {
        return Some(InsertGroup::Whitespace);
    }
    Some(InsertGroup::NonWhitespace)
}

fn insert_group_last(text: &str) -> Option<InsertGroup> {
    text.chars().last().and_then(insert_group_for_char)
}

fn insert_group_single(text: &str) -> Option<InsertGroup> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    insert_group_for_char(ch)
}

#[derive(Clone, Debug)]
pub(crate) struct TextEdit {
    pub(crate) start: usize,
    pub(crate) deleted: String,
    pub(crate) inserted: String,
    pub(crate) cursor_before: usize,
    pub(crate) anchor_before: Option<usize>,
    pub(crate) cursor_after: usize,
    pub(crate) anchor_after: Option<usize>,
    pub(crate) kind: TextEditKind,
    pub(crate) metadata: Option<Box<EditMetadata>>,
}

/// A text edit description for external consumers (e.g. LSP clients).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TextEditEvent {
    /// Start byte index of the edit.
    pub start: usize,
    /// Deleted text.
    pub deleted: Arc<str>,
    /// Inserted text.
    pub inserted: Arc<str>,
    /// Cursor before the edit.
    pub cursor_before: usize,
    /// Selection anchor before the edit.
    pub anchor_before: Option<usize>,
    /// Cursor after the edit.
    pub cursor_after: usize,
    /// Selection anchor after the edit.
    pub anchor_after: Option<usize>,
    /// Edit kind.
    pub kind: TextEditKind,
}

impl TextEditEvent {
    /// Map a nonempty half-open range from the old text to the edited text.
    ///
    /// Pass UTF-8 byte boundaries in the old text. Insertions strictly inside
    /// the range extend it. Insertions at either edge stay outside. A replacement
    /// touching an end keeps only the surviving text. A replacement strictly
    /// inside the range remains between the two surviving parts.
    ///
    /// Returns `None` for empty ranges and ranges with no surviving text.
    /// A multi-cursor event describes a single replacement spanning all edits.
    ///
    /// Use this in `on_edit` to update [`TextAreaDecoration`](crate::TextAreaDecoration)
    /// ranges after accepting the edit.
    ///
    /// ```
    /// use tui_lipan::{TextAreaDecoration, TextEditEvent};
    ///
    /// fn update_styles(styles: &mut Vec<TextAreaDecoration>, edit: &TextEditEvent) {
    ///     styles.retain_mut(|style| {
    ///         let Some(range) = edit.map_range(style.range.clone()) else {
    ///             return false;
    ///         };
    ///         style.range = range;
    ///         true
    ///     });
    /// }
    /// ```
    pub fn map_range(&self, range: Range<usize>) -> Option<Range<usize>> {
        if range.is_empty() {
            return None;
        }
        let old_end = self.start.checked_add(self.deleted.len())?;
        let new_end = self.start.checked_add(self.inserted.len())?;
        // Anchor the beginning to the character on its right, and the end
        // to the character on its left. An endpoint inside removed text
        // moves inward to the nearest surviving part of the range.
        let start = if range.start < self.start {
            range.start
        } else {
            new_end.checked_add(range.start.saturating_sub(old_end))?
        };
        let end = if range.end <= old_end {
            range.end.min(self.start)
        } else {
            new_end.checked_add(range.end - old_end)?
        };
        (start < end).then_some(start..end)
    }
}

impl From<&TextEdit> for TextEditEvent {
    fn from(edit: &TextEdit) -> Self {
        Self {
            start: edit.start,
            deleted: Arc::from(edit.deleted.as_str()),
            inserted: Arc::from(edit.inserted.as_str()),
            cursor_before: edit.cursor_before,
            anchor_before: edit.anchor_before,
            cursor_after: edit.cursor_after,
            anchor_after: edit.anchor_after,
            kind: edit.kind,
        }
    }
}

impl TextEdit {
    pub(crate) fn apply_to(
        &self,
        text: &mut String,
        cursor: &mut usize,
        anchor: &mut Option<usize>,
    ) -> Option<RestoredMetadata> {
        let end = self.start.saturating_add(self.deleted.len());
        text.replace_range(self.start..end, &self.inserted);
        *cursor = self.cursor_after;
        *anchor = self.anchor_after;
        self.metadata.as_deref().map(|meta| RestoredMetadata {
            history_replay: false,
            images: meta.images_after.clone(),
            sentinels: meta.sentinels_after.clone(),
        })
    }

    pub(crate) fn undo_on(
        &self,
        text: &mut String,
        cursor: &mut usize,
        anchor: &mut Option<usize>,
    ) -> Option<RestoredMetadata> {
        let end = self.start.saturating_add(self.inserted.len());
        text.replace_range(self.start..end, &self.deleted);
        *cursor = self.cursor_before;
        *anchor = self.anchor_before;
        self.metadata.as_deref().map(|meta| RestoredMetadata {
            history_replay: false,
            images: meta.images_before.clone(),
            sentinels: meta.sentinels_before.clone(),
        })
    }

    /// Only detach a shared group once we know the new edit belongs to it.
    pub(crate) fn try_merge(self: &mut Arc<Self>, other: &Self) -> bool {
        if self.kind != other.kind
            || self.metadata.is_some()
            || other.metadata.is_some()
            || self.anchor_before.is_some()
            || self.anchor_after.is_some()
            || other.anchor_before.is_some()
            || other.anchor_after.is_some()
        {
            return false;
        }

        match self.kind {
            TextEditKind::DeleteBackspace
                if self.inserted.is_empty()
                    && other.inserted.is_empty()
                    && other.cursor_before == self.cursor_after
                    && other.start.saturating_add(other.deleted.len()) == self.start =>
            {
                let edit = Arc::make_mut(self);
                edit.start = other.start;
                edit.deleted.insert_str(0, &other.deleted);
                edit.cursor_after = other.cursor_after;
            }
            TextEditKind::DeleteForward
                if self.inserted.is_empty()
                    && other.inserted.is_empty()
                    && self.start == other.start
                    && self.cursor_before == other.cursor_before
                    && self.cursor_after == other.cursor_after =>
            {
                Arc::make_mut(self).deleted.push_str(&other.deleted);
            }
            TextEditKind::Insert
                if self.deleted.is_empty()
                    && other.deleted.is_empty()
                    && other.cursor_before == self.cursor_after
                    && other.start == self.start.saturating_add(self.inserted.len()) =>
            {
                // Keep trailing spaces with a word, but start a new group after whitespace.
                let (Some(tail), Some(next)) = (
                    insert_group_last(&self.inserted),
                    insert_group_single(&other.inserted),
                ) else {
                    return false;
                };
                if tail == InsertGroup::Whitespace && next == InsertGroup::NonWhitespace {
                    return false;
                }
                let edit = Arc::make_mut(self);
                edit.inserted.push_str(&other.inserted);
                edit.cursor_after = other.cursor_after;
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextEditor;

    #[test]
    fn mapped_decoration_tracks_surviving_utf8_text() {
        for (change, inserted, expected) in [
            (0..0, "🎯", Some("é界z")),
            (1..1, "🎯", Some("é界z")),
            (3..3, "🎯", Some("é🎯界z")),
            (7..7, "🎯", Some("é界z")),
            (8..8, "🎯", Some("é界z")),
            (0..1, "", Some("é界z")),
            (0..3, "🎯", Some("界z")),
            (3..6, "🎯", Some("é🎯z")),
            (3..6, "", Some("éz")),
            (6..8, "🎯", Some("é界")),
            (1..7, "🎯", None),
            (0..8, "", None),
        ] {
            let mut editor = TextEditor::new("aé界zb");
            editor.replace_range(change.start, change.end, inserted, TextEditKind::Replace);
            let edit = editor.take_last_edit().unwrap();
            let mapped = edit.map_range(1..7);
            assert_eq!(mapped.map(|r| &editor.text()[r]), expected, "{edit:?}");
            assert_eq!(edit.map_range(3..3), None);
        }
    }
}
