//! A single paint pass, shared by all presentation targets.

use super::buffer::Buffer;
use super::layout::{Position, Rect};
use super::primitives::Widget;
use super::style::Style;

pub(crate) struct Frame<'a> {
    buffer: &'a mut Buffer,
    cursor: Option<Position>,
    // Valid only until another painter gets mutable access to the buffer.
    blank: Option<(Rect, Style)>,
}

impl<'a> Frame<'a> {
    pub(crate) fn new(buffer: &'a mut Buffer) -> Self {
        Self {
            buffer,
            cursor: None,
            blank: None,
        }
    }

    pub(crate) fn area(&self) -> Rect {
        self.buffer.area
    }

    pub(crate) fn buffer_mut(&mut self) -> &mut Buffer {
        self.blank = None;
        self.buffer
    }

    /// Nested containers can request the same opaque fill. Only reuse cells
    /// painted in this pass, with the entire resolved style unchanged.
    pub(super) fn fill_blank(&mut self, area: Rect, style: Style) {
        if let Some((outer, previous)) = self.blank
            && previous == style
            && outer.intersection(area) == area
        {
            #[cfg(debug_assertions)]
            {
                let mut expected = super::buffer::Cell::EMPTY;
                expected.set_style(style);
                debug_assert!(area.positions().all(|pos| self.buffer[pos] == expected));
            }
            return;
        }
        self.buffer.paint_blanks(area, style, false);
        self.blank = Some((area, style));
    }

    pub(crate) fn cursor_position(&self) -> Option<Position> {
        self.cursor
    }

    pub(crate) fn set_cursor_position(&mut self, position: impl Into<Position>) {
        self.cursor = Some(position.into());
    }

    pub(crate) fn render_widget(&mut self, widget: impl Widget, area: Rect) {
        widget.render(area, self.buffer_mut());
    }
}
