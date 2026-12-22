//! The mark an inspector puts on a widget.

use std::cell::RefCell;
use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use super::{
    current_render_terminal_bg, from_cell_color, resolve_host_palette_color, to_cell_color,
};
use crate::render::buffer::Buffer;
use crate::render::layout::Rect as BufferRect;
use crate::render::primitives::{Paragraph, Widget};
use crate::render::style::{Color as RColor, Modifier, Style};
use crate::style::{Color, Rect};

/// Deliberately loud and unlike any theme accent, so it reads as an annotation rather than as UI a
/// widget drew for itself.
const MARK: Color = Color::Rgb(255, 0, 128);
/// Strong enough to find on a full screen, weak enough to read the widget through.
const TINT: f32 = 0.35;

thread_local! {
    static CURRENT: RefCell<Option<Highlight>> = const { RefCell::new(None) };
}

/// A widget marked for whoever is looking at the screen.
///
/// The mark is laid over the finished cells, whether or not the widget styles itself for hover or
/// focus. Each painted region gets its own part of it, so partial repaints stay partial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Highlight {
    pub(crate) rect: Rect,
    /// A name tag next to the widget.
    pub(crate) label: Option<Arc<str>>,
    /// What to keep unmarked: the panel that describes the widget.
    pub(crate) except: Rect,
}

impl Highlight {
    pub(crate) fn new(rect: Rect) -> Self {
        Self {
            rect,
            label: None,
            except: Rect::default(),
        }
    }

    /// Mark the part of the widget in `region` of a frame covering `area`.
    pub(crate) fn paint(&self, buffer: &mut Buffer, area: BufferRect, region: BufferRect) {
        let place = |rect: Rect| Rect {
            x: rect.x.saturating_add_unsigned(area.x),
            y: rect.y.saturating_add_unsigned(area.y),
            ..rect
        };
        let (rect, except) = (place(self.rect), place(self.except));
        for y in region.top()..region.bottom() {
            for x in region.left()..region.right() {
                let (column, row) = (x as i16, y as i16);
                if rect.contains(column, row)
                    && !except.contains(column, row)
                    && let Some(cell) = buffer.cell_mut((x, y))
                {
                    let (fg, bg) = tinted(cell.fg, cell.bg, cell.modifier);
                    (cell.fg, cell.bg) = (fg, bg);
                }
            }
        }
        self.paint_label(buffer, area, region, rect, except);
    }

    /// Put the tag above the widget, else below it, else in its first row.
    fn paint_label(
        &self,
        buffer: &mut Buffer,
        area: BufferRect,
        region: BufferRect,
        rect: Rect,
        except: Rect,
    ) {
        let Some(label) = &self.label else {
            return;
        };
        let (left, top) = (rect.x.max(area.x as i16), rect.y.max(area.y as i16));
        let bottom = if except.is_empty() {
            area.bottom() as i16
        } else {
            except.y
        };
        let below = rect.y.saturating_add_unsigned(rect.h);
        let row = if top > area.y as i16 {
            top - 1
        } else if below < bottom {
            below
        } else {
            top
        };
        if row >= bottom || !(region.top()..region.bottom()).contains(&(row as u16)) {
            return;
        }
        let width = u16::try_from(label.width())
            .unwrap_or(u16::MAX)
            .min(area.width);
        // A tag wider than the room beside the widget's edge moves left to stay whole.
        let left = (left as u16).min(area.right().saturating_sub(width));
        let style = Style::default()
            .fg(RColor::Rgb(255, 255, 255))
            .bg(to_cell_color(MARK))
            .add_modifier(Modifier::BOLD);
        let tag = BufferRect::new(left, row as u16, width, 1);
        let mut painted = Buffer::empty(tag);
        Paragraph::new(label.to_string())
            .style(style)
            .render(tag, &mut painted);
        for x in tag.left().max(region.left())..tag.right().min(region.right()) {
            if let (Some(cell), Some(tagged)) =
                (buffer.cell_mut((x, tag.y)), painted.cell((x, tag.y)))
            {
                *cell = tagged.clone();
            }
        }
    }
}

/// The colors of a cell with the mark laid over what shows as its background.
fn tinted(fg: RColor, bg: RColor, modifier: Modifier) -> (RColor, RColor) {
    let blend = |color: RColor| {
        let color = resolve_host_palette_color(from_cell_color(color));
        to_cell_color(color.blend_toward(MARK, TINT))
    };
    if modifier.contains(Modifier::REVERSED) {
        let shown = if fg == RColor::Reset {
            RColor::Rgb(204, 204, 204)
        } else {
            fg
        };
        return (blend(shown), bg);
    }
    if bg != RColor::Reset {
        return (fg, blend(bg));
    }
    match current_render_terminal_bg() {
        Some(host) => (fg, blend(host)),
        // The host's own colors are unknown, so the text must not be left to it either.
        None if fg == RColor::Reset => (RColor::Rgb(255, 255, 255), blend(RColor::Black)),
        None => (fg, blend(RColor::Black)),
    }
}

/// RAII guard restoring the previous highlight on drop.
pub(crate) struct HighlightScope(Option<Highlight>);

impl Drop for HighlightScope {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

/// Install the highlight for the current draw.
pub(crate) fn push_render_highlight(highlight: Option<Highlight>) -> HighlightScope {
    HighlightScope(CURRENT.replace(highlight))
}

/// Paint the current draw's highlight, if any, into `region` of a frame covering `area`.
pub(crate) fn paint_render_highlight(buffer: &mut Buffer, area: BufferRect, region: BufferRect) {
    CURRENT.with_borrow(|highlight| {
        if let Some(highlight) = highlight {
            highlight.paint(buffer, area, region);
        }
    });
}

/// Whether the current draw marks a widget.
pub(crate) fn has_render_highlight() -> bool {
    CURRENT.with_borrow(Option::is_some)
}
