//! An input method's preedit, drawn where the focused widget placed its caret.
//!
//! The runner installs the focused widget's preedit around each paint. It is drawn over the tree,
//! underlined, from the caret on, and the caret moves to where the input method puts it. It is
//! never part of a widget's value, and never reaches a pane's program.

use std::cell::{Cell, RefCell};

use ratatui::layout::Position;
use ratatui::style::Modifier;
use unicode_segmentation::UnicodeSegmentation;

use crate::host::Preedit;

thread_local! {
    static PREEDIT: RefCell<Option<Preedit>> = const { RefCell::new(None) };
}

/// Shows `preedit` in the paints made while this lives.
pub(crate) struct PreeditScope(Option<Preedit>);

impl PreeditScope {
    pub(crate) fn install(preedit: Option<Preedit>) -> Self {
        Self(PREEDIT.with(|slot| slot.replace(preedit)))
    }
}

impl Drop for PreeditScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        PREEDIT.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// Whether a preedit shows, so a paint cannot be partial.
pub(crate) fn showing() -> bool {
    PREEDIT.with(|slot| slot.borrow().is_some())
}

/// Draw the preedit from the caret the tree placed in `cursor`, and move the caret into it.
pub(super) fn paint(buffer: &mut ratatui::buffer::Buffer, cursor: &Cell<Option<Position>>) {
    PREEDIT.with(|slot| {
        let slot = slot.borrow();
        let (Some(preedit), Some(caret)) = (slot.as_ref(), cursor.get()) else {
            return;
        };
        let area = buffer.area;
        let right = area.x.saturating_add(area.width);
        let mut x = caret.x;
        let mut caret_column = None;
        for (offset, grapheme) in preedit.text.grapheme_indices(true) {
            if preedit.cursor.is_some_and(|(start, _)| start == offset) {
                caret_column = Some(x);
            }
            let width = crate::utils::spans::display_width(grapheme).max(1) as u16;
            if x.saturating_add(width) > right {
                break;
            }
            if let Some(cell) = buffer.cell_mut(Position::new(x, caret.y)) {
                cell.set_symbol(grapheme);
                cell.modifier.insert(Modifier::UNDERLINED);
            }
            for blank in 1..width {
                if let Some(cell) = buffer.cell_mut(Position::new(x + blank, caret.y)) {
                    cell.set_symbol("");
                    cell.modifier.insert(Modifier::UNDERLINED);
                }
            }
            x += width;
        }
        let at_end = preedit
            .cursor
            .is_some_and(|(start, _)| start >= preedit.text.len());
        if at_end {
            caret_column = Some(x.min(right.saturating_sub(1)));
        }
        cursor.set(caret_column.map(|column| Position::new(column, caret.y)));
    });
}
