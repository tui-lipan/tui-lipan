//! A single paint pass, shared by all presentation targets.

use super::buffer::Buffer;
use super::layout::{Position, Rect};
use super::primitives::Widget;
use super::style::Style;

pub(crate) struct Frame<'a> {
    buffer: &'a mut Buffer,
    cursor: Option<Position>,
    background: Background,
}

enum Background {
    PendingReset,
    PendingInterior(Rect, Style),
    Blank(Rect, Style),
    Painted,
}

impl<'a> Frame<'a> {
    pub(crate) fn new(buffer: &'a mut Buffer) -> Self {
        Self {
            buffer,
            cursor: None,
            background: Background::Painted,
        }
    }

    /// Begin a full repaint of recycled storage. A first opaque fill can
    /// initialize the cells itself. Finish through `buffer_mut` even for an
    /// empty tree so the reset takes effect before presenting the buffer.
    pub(crate) fn fresh(buffer: &'a mut Buffer) -> Self {
        Self {
            background: Background::PendingReset,
            ..Self::new(buffer)
        }
    }

    pub(crate) fn area(&self) -> Rect {
        self.buffer.area
    }

    pub(crate) fn buffer_mut(&mut self) -> &mut Buffer {
        match self.background {
            Background::PendingReset => self.buffer.reset(),
            Background::PendingInterior(area, style) => {
                self.buffer.paint_blanks(area, style, false)
            }
            _ => {}
        }
        self.background = Background::Painted;
        self.buffer
    }

    /// Draw only the border ring. The caller must treat the interior as
    /// blank when looking at neighbors until the next buffer access.
    pub(super) fn border_buffer(&mut self, area: Rect, style: Style) -> &mut Buffer {
        debug_assert_eq!(area.intersection(self.area()), area);
        if matches!(self.background, Background::PendingReset) {
            self.buffer.reset_outside(area);
        } else {
            self.buffer_mut();
        }
        self.background = Background::PendingInterior(area, style);
        self.buffer
    }

    /// Only a writer replacing the whole interior may discard the fill.
    /// Crossing-glyph cleanup reads both edges before writing. Materialize
    /// first if a stale continuation could make it clear the wrong cells.
    pub(super) fn replacing(&mut self, area: Rect) -> &mut Buffer {
        if let Background::PendingInterior(pending, _) = self.background
            && area == pending
            && (area.y..area.bottom()).all(|y| {
                self.buffer[(area.x, y)].offset() == 0
                    && (area.right() == self.area().right()
                        || self.buffer[(area.right(), y)].offset() == 0)
            })
        {
            self.background = Background::Painted;
            return self.buffer;
        }
        self.buffer_mut()
    }

    /// Nested containers can request the same opaque fill. Only reuse cells
    /// painted in this pass, with the entire resolved style unchanged.
    pub(super) fn fill_blank(&mut self, area: Rect, style: Style) {
        if let Background::Blank(outer, previous) = self.background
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
        if matches!(self.background, Background::PendingReset) && area == self.area() {
            // A plain fill preserves graphics commands from this pass.
            // Recycled storage can still have commands from an earlier pass.
            self.buffer.clear_styled(area, style);
        } else {
            self.replacing(area).paint_blanks(area, style, false);
        }
        self.background = Background::Blank(area, style);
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
