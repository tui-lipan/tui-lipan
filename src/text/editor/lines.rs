use super::TextEditor;
use crate::text::edit::{TextEdit, TextEditKind};
use crate::{LineIndex, TextPosition};

impl TextEditor {
    /// Discover foldable indentation blocks in logical line order.
    ///
    /// Each half-open range starts with the header and ends after the last
    /// indented, nonblank line. Nested headers get their own ranges. Tabs
    /// advance to the next tab stop, with a minimum tab width of one.
    pub fn indentation_folds(&self, tab_width: u8) -> Vec<std::ops::Range<usize>> {
        let tab = usize::from(tab_width.max(1));
        let mut blocks: Vec<std::ops::Range<usize>> = Vec::new();
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut previous = None;
        for (row, line) in self.text().lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let mut indent = 0;
            for byte in line.bytes() {
                match byte {
                    b' ' => indent += 1,
                    b'\t' => indent += tab - indent % tab,
                    _ => break,
                }
            }
            if let Some((header, level)) = previous {
                while let Some(&(depth, index)) = open.last()
                    && depth >= indent
                {
                    blocks[index].end = header + 1;
                    open.pop();
                }
                if indent > level {
                    open.push((level, blocks.len()));
                    blocks.push(header..row + 1);
                }
            }
            previous = Some((row, indent));
        }
        if let Some((last, _)) = previous {
            for (_, index) in open {
                blocks[index].end = last + 1;
            }
        }
        blocks
    }

    /// Move to a zero-based logical line and Unicode scalar column, clearing selection.
    /// Both coordinates clamp to the text. This does not add an undo step.
    pub fn go_to_position(&mut self, position: TextPosition) -> bool {
        let target = LineIndex::new(self.text()).position_to_byte(self.text(), position);
        self.visual_nav_col = None;
        self.visual_row_end = None;
        self.move_to_byte(target)
    }

    /// Extend the selection to a clamped position using [`Self::go_to_position`] coordinates.
    pub fn select_to_position(&mut self, position: TextPosition) -> bool {
        let target = LineIndex::new(self.text()).position_to_byte(self.text(), position);
        self.visual_nav_col = None;
        self.visual_row_end = None;
        self.select_to_byte(target)
    }

    /// Replace the selection with a newline and the current line's leading spaces
    /// and tabs up to the insertion point.
    pub fn insert_indented_newline(&mut self) -> bool {
        let at = self.selection().map_or(self.cursor(), |(start, _)| start);
        let before = self.text()[..at].rsplit('\n').next().unwrap_or_default();
        let indent = before.len() - before.trim_start_matches([' ', '\t']).len();
        self.insert_str(&format!("\n{}", &before[..indent]))
    }

    /// Indent every touched logical line as a single undo step. A selection ending
    /// at the next line's start excludes that line. Accepts only spaces and tabs.
    pub fn indent_lines(&mut self, indent: &str) -> bool {
        if indent.is_empty() || !indent.bytes().all(|b| matches!(b, b' ' | b'\t')) {
            return false;
        }
        self.edit_line_prefixes(|_| (0, 0, indent))
    }

    /// Remove one leading tab or up to `width` spaces from each touched line.
    pub fn outdent_lines(&mut self, width: u8) -> bool {
        self.edit_line_prefixes(|line| {
            let removed = if line.starts_with('\t') {
                1
            } else {
                line.bytes()
                    .take(width as usize)
                    .take_while(|&b| b == b' ')
                    .count()
            };
            (0, removed, "")
        })
    }

    /// Toggle a line comment marker after indentation on each nonblank touched
    /// line. If all are commented, remove the marker and one optional space.
    pub fn toggle_line_comment(&mut self, marker: &str) -> bool {
        if marker.is_empty() || marker.contains(char::is_whitespace) {
            return false;
        }
        let uncomment = self.text()[self.touched_lines()].split('\n').all(|line| {
            let content = line.trim_start_matches([' ', '\t']);
            content.is_empty() || content.starts_with(marker)
        });
        let prefix = format!("{marker} ");
        self.edit_line_prefixes(|line| {
            let content = line.trim_start_matches([' ', '\t']);
            let offset = line.len() - content.len();
            if content.is_empty() {
                (offset, 0, "")
            } else if uncomment {
                (
                    offset,
                    marker.len() + usize::from(content.starts_with(&prefix)),
                    "",
                )
            } else {
                (offset, 0, &prefix)
            }
        })
    }

    fn touched_lines(&self) -> std::ops::Range<usize> {
        let text = self.text();
        let (lo, hi) = self.selection().unwrap_or((self.cursor(), self.cursor()));
        let start = text[..lo].rfind('\n').map_or(0, |i| i + 1);
        let end = if hi > lo && text[..hi].ends_with('\n') {
            hi - 1
        } else {
            text[hi..].find('\n').map_or(text.len(), |i| hi + i)
        };
        start..end
    }

    // Record a single range replacement with both endpoints already remapped.
    // Updating the selection after recording would lose it on redo and in on_edit.
    fn edit_line_prefixes<'a>(&mut self, change: impl Fn(&str) -> (usize, usize, &'a str)) -> bool {
        let range = self.touched_lines();
        let old = &self.text()[range.clone()];
        let mut inserted = String::with_capacity(old.len());
        let mut cursor = self.cursor();
        let mut anchor = self.anchor();
        for (i, line) in old.split('\n').enumerate() {
            if i != 0 {
                inserted.push('\n');
            }
            let (offset, remove, add) = change(line);
            let at = range.start + inserted.len() + offset;
            for position in std::iter::once(&mut cursor).chain(anchor.iter_mut()) {
                if *position >= at {
                    *position = at + add.len() + position.saturating_sub(at + remove);
                }
            }
            inserted.push_str(&line[..offset]);
            inserted.push_str(add);
            inserted.push_str(&line[offset + remove..]);
        }
        if old == inserted {
            return false;
        }
        let edit = TextEdit {
            start: range.start,
            deleted: old.to_owned(),
            inserted,
            cursor_before: self.cursor(),
            anchor_before: self.anchor(),
            cursor_after: cursor,
            anchor_after: anchor.filter(|a| *a != cursor),
            kind: TextEditKind::Replace,
            metadata: None,
        };
        self.core.record_edit(edit);
        self.visual_nav_col = None;
        self.visual_row_end = None;
        true
    }
}
