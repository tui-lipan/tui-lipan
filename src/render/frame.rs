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
                let middle = Rect::new(area.x + 1, area.y, area.width - 2, area.height);
                self.buffer.paint_blanks(middle, style, false)
            }
            _ => {}
        }
        self.background = Background::Painted;
        self.buffer
    }

    /// The border reads the adjacent symbols to preserve titles on shared
    /// seams. Paint both sides now and defer only the middle of the interior.
    pub(super) fn border_buffer(&mut self, area: Rect, style: Style) -> &mut Buffer {
        let buf = self.buffer_mut();
        debug_assert_eq!(area.intersection(buf.area), area);
        debug_assert!(area.width > 2);
        let side = Rect::new(area.x, area.y, 1, area.height);
        buf.paint_blanks(side, style, false);
        let right = Rect {
            x: area.right() - 1,
            ..side
        };
        buf.paint_blanks(right, style, false);
        self.background = Background::PendingInterior(area, style);
        self.buffer
    }

    /// Only a writer replacing the whole interior may discard the fill.
    /// A continuation just outside the right edge can refer back into the
    /// interior during crossing-glyph cleanup, so settle that case first.
    pub(super) fn replacing(&mut self, area: Rect) -> &mut Buffer {
        if let Background::PendingInterior(pending, _) = self.background
            && area == pending
            && (area.right() == self.area().right()
                || (area.y..area.bottom()).all(|y| self.buffer[(area.right(), y)].offset() == 0))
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
