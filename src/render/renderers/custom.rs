use std::rc::Rc;

use unicode_segmentation::UnicodeSegmentation;

use crate::core::node::Node;
use crate::render::buffer::TextRun;
use crate::render::common::{finalize_style, to_cell_style};
use crate::render::layout::Rect as BufferRect;
use crate::render::tree::RenderState;
use crate::style::{Rect, Style};
use crate::widgets::CustomCanvas;
use crate::widgets::internal::{CustomArea, CustomWidgetNode, Drawing};

pub(crate) fn render_custom_widget(
    state: &mut RenderState<'_, '_, '_>,
    node: &Node,
    custom: &CustomWidgetNode,
    rect: Rect,
    clip: BufferRect,
) {
    let visible = clip.intersection(state.f.current_area());
    if visible.is_empty() {
        return;
    }
    let (left, top) = rect.local_point(visible.x, visible.y);
    let area = CustomArea {
        width: rect.w,
        height: rect.h,
        columns: left..left.saturating_add(visible.width).min(rect.w),
        rows: top..top.saturating_add(visible.height).min(rect.h),
        focused: state.ctx.focused == Some(node.id),
        focus_visible: state.has_visible_focus(node.id),
        hovered: state.ctx.hovered == Some(node.id),
        disabled: custom.widget.disabled,
    };
    let theme = node.shared_active_theme();
    let policy = state.ctx.contrast_policy;
    let buffer = state.f.buffer_mut();
    let mut paint = |x: u16, y: u16, text: &str, style: Style| {
        let style = to_cell_style(finalize_style(style, None, policy));
        buffer.set_stringn(
            visible.x + (x - left),
            visible.y + (y - top),
            text,
            usize::from(area.columns.end - x),
            style,
        );
    };

    if let Some(saved) = custom.drawing.borrow().as_ref()
        && saved.area == area
        && &saved.theme == theme
    {
        for (x, y, range, style) in &saved.writes {
            paint(*x, *y, &saved.text[range.clone()], *style);
        }
        return;
    }

    let mut drawing = custom.widget.revision.map(|_| Drawing {
        area: area.clone(),
        theme: Rc::clone(theme),
        text: String::new(),
        writes: Vec::new(),
    });
    (custom.widget.draw)(&mut CustomCanvas {
        area: &area,
        theme,
        write: &mut |x, y, text, style| {
            // The buffer clips the right edge itself. Only scan the line here
            // if skipping a prefix or retaining a bounded copy.
            if drawing.is_none() && x >= left {
                paint(x, y, text, style);
                return;
            }
            let (x, text) = clip_line(x, text, left, area.columns.end);
            if text.is_empty() {
                return;
            }
            paint(x, y, text, style);
            if let Some(saved) = &mut drawing {
                let start = saved.text.len();
                saved.text.push_str(text);
                saved.writes.push((x, y, start..saved.text.len(), style));
            }
        },
    });
    if drawing.is_some() {
        custom.drawing.replace(drawing);
    }
}

// Use the same grapheme widths as the buffer. A cluster crossing the left edge
// leaves its visible tail untouched, without shifting the following text.
fn clip_line(mut x: u16, mut text: &str, left: u16, right: u16) -> (u16, &str) {
    let mut rest = text.graphemes(true);
    while x < left {
        let Some(run) = TextRun::next(&mut rest, left - x) else {
            return (left, "");
        };
        x = x.saturating_add(run.width());
        text = rest.as_str();
    }
    let start = x;
    let mut end = 0;
    while x < right {
        let Some(run) = TextRun::next(&mut rest, right - x) else {
            break;
        };
        if run.width() > right - x {
            break;
        }
        x += run.width();
        end = text.len() - rest.as_str().len();
    }
    (start, &text[..end])
}
