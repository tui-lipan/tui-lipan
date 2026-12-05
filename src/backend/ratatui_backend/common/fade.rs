//! Edge fading for clipped text.

use ratatui::buffer::Buffer;

use crate::style::Color;

use super::{from_ratatui_color, to_ratatui_color};

/// Fade the foreground of cells in `x0..x1` on row `y` toward each cell's own background.
///
/// The cell at a faded edge ends up nearly background, and the ramp reaches the normal
/// foreground after `width` columns, so clipped text reads as continuing past the edge
/// instead of stopping abruptly. `left` and `right` select the edges; both may be set when
/// a window is clipped on both sides. A cell whose background is `Reset` (the terminal
/// default) blends toward `fallback_bg` instead, when one is known.
pub(crate) fn fade_edge_cells(
    buf: &mut Buffer,
    y: u16,
    x0: u16,
    x1: u16,
    width: u16,
    edges: (f32, f32),
    fallback_bg: Option<Color>,
) {
    let (left, right) = edges;
    if width == 0 || (left <= 0.0 && right <= 0.0) {
        return;
    }
    let area = buf.area;
    if y < area.y || y >= area.bottom() {
        return;
    }
    let x0 = x0.max(area.x);
    let x1 = x1.min(area.right()).max(x0);
    if x1 <= x0 {
        return;
    }

    for x in x0..x1 {
        let alpha = edge_fade_alpha(x, x0, x1, width, left, right);
        if alpha <= 0.0 {
            continue;
        }
        let cell = &mut buf[(x, y)];
        let fg = from_ratatui_color(cell.fg);
        if matches!(fg, Color::Reset | Color::Backdrop | Color::Transparent) {
            // Nothing to blend: the terminal default is not a concrete colour.
            continue;
        }
        let bg = match from_ratatui_color(cell.bg) {
            Color::Reset | Color::Backdrop | Color::Transparent => match fallback_bg {
                Some(bg) => bg,
                None => continue,
            },
            bg => bg,
        };
        cell.fg = to_ratatui_color(fg.blend_toward(bg, alpha));
    }
}

/// Blend strength at `x`: `1.0` at a faded edge, falling to `0.0` after `width` columns.
fn edge_fade_alpha(x: u16, x0: u16, x1: u16, width: u16, left: f32, right: f32) -> f32 {
    let ramp =
        |distance: u16| (1.0 - (f32::from(distance) + 0.5) / f32::from(width)).clamp(0.0, 1.0);
    let mut alpha: f32 = 0.0;
    alpha = alpha.max(ramp(x.saturating_sub(x0)) * left.clamp(0.0, 1.0));
    alpha = alpha.max(ramp(x1.saturating_sub(1).saturating_sub(x)) * right.clamp(0.0, 1.0));
    alpha
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Color as RColor;

    use super::fade_edge_cells;

    fn row() -> Buffer {
        let area = Rect::new(0, 0, 8, 1);
        let mut buf = Buffer::empty(area);
        for x in 0..8 {
            buf[(x, 0)].set_symbol("x");
            buf[(x, 0)].fg = RColor::White;
            buf[(x, 0)].bg = RColor::Black;
        }
        buf
    }

    #[test]
    fn right_edge_fades_to_background_and_keeps_the_interior() {
        let mut buf = row();
        fade_edge_cells(&mut buf, 0, 0, 8, 4, (0.0, 1.0), None);

        assert_eq!(buf[(0, 0)].fg, RColor::White);
        assert_eq!(buf[(3, 0)].fg, RColor::White);
        assert_eq!(buf[(7, 0)].fg, RColor::Rgb(32, 32, 32));
        let second_last = buf[(6, 0)].fg;
        let third_last = buf[(5, 0)].fg;
        assert_ne!(second_last, RColor::White);
        assert_ne!(third_last, RColor::White);
        assert_ne!(second_last, third_last);
    }

    #[test]
    fn left_edge_fades_from_the_other_side() {
        let mut buf = row();
        fade_edge_cells(&mut buf, 0, 0, 8, 4, (1.0, 0.0), None);

        assert_eq!(buf[(0, 0)].fg, RColor::Rgb(32, 32, 32));
        assert_eq!(buf[(4, 0)].fg, RColor::White);
    }

    #[test]
    fn both_edges_fade_a_narrow_window() {
        let mut buf = row();
        fade_edge_cells(&mut buf, 0, 2, 6, 4, (1.0, 1.0), None);

        assert_eq!(buf[(2, 0)].fg, RColor::Rgb(32, 32, 32));
        assert_eq!(buf[(5, 0)].fg, RColor::Rgb(32, 32, 32));
        assert_eq!(buf[(1, 0)].fg, RColor::White);
        assert_eq!(buf[(6, 0)].fg, RColor::White);
    }

    #[test]
    fn reset_foreground_is_left_alone() {
        let mut buf = row();
        buf[(7, 0)].fg = RColor::Reset;
        fade_edge_cells(&mut buf, 0, 0, 8, 4, (0.0, 1.0), None);
        assert_eq!(buf[(7, 0)].fg, RColor::Reset);
    }

    #[test]
    fn row_outside_the_buffer_is_ignored() {
        let mut buf = row();
        let before = buf[(0, 0)].fg;
        fade_edge_cells(&mut buf, 3, 0, 8, 4, (1.0, 1.0), None);
        assert_eq!(buf[(0, 0)].fg, before);
    }
}
