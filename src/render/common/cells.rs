use crate::render::buffer::{Buffer, Cell, glyph_width};
use crate::render::layout::Rect as RRect;
use crate::render::style::{Color as RColor, Style as RStyle};

use crate::app::ContrastPolicy;
use crate::render::decorations::clear_modifiers;
use crate::style::{Color, EffectCell, Rect, Style};

use super::colors::to_cell_color;
use super::convert::{
    blend_paint_over_cell, style_has_alpha_paint, style_paints_bg, to_buffer_rect,
    to_cell_style_with_terminal_bg,
};
use super::style_resolve::finalize_style;

pub(crate) struct ClipBounds {
    pub min_x: i32,
    pub min_y: i32,
    pub max_x: i32,
    pub max_y: i32,
}

impl ClipBounds {
    /// Create clip bounds from a lipan Rect.
    #[inline]
    pub fn from_rect(r: Rect) -> Self {
        Self {
            min_x: r.x as i32,
            min_y: r.y as i32,
            max_x: r.x as i32 + r.w as i32,
            max_y: r.y as i32 + r.h as i32,
        }
    }

    /// Create clip bounds from a buffer rectangle.
    #[inline]
    pub fn from_rrect(r: RRect) -> Self {
        Self {
            min_x: r.x as i32,
            min_y: r.y as i32,
            max_x: r.x as i32 + r.width as i32,
            max_y: r.y as i32 + r.height as i32,
        }
    }

    /// Check if a point is within bounds.
    #[inline]
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.min_x && y >= self.min_y && x < self.max_x && y < self.max_y
    }

    /// Create bounds that represent "no clipping" (everything passes).
    #[inline]
    pub fn unbounded() -> Self {
        Self {
            min_x: i32::MIN,
            min_y: i32::MIN,
            max_x: i32::MAX,
            max_y: i32::MAX,
        }
    }
}

/// Resolve the final interactive style from base + state-dependent patches.
///
/// Priority: disabled > (hover + focus).
/// When disabled, only `disabled_style` is applied so disabled remains terminal.
/// When not disabled, hover is transient and focus is durable: concrete fields
/// follow hover then focus precedence, while hover effects compose afterward.
///
/// Cascade semantics for color transforms (`transform_fg` / `transform_bg`):
/// transient hover effects compose after durable focus concrete colors have
/// resolved, while disabled remains terminal and bypasses hover/focus.
pub(crate) struct DrawCellClip<'a> {
    pub clip: &'a ClipBounds,
    pub buf_bounds: &'a ClipBounds,
}

pub(crate) struct DrawCellStyledCtx<'a> {
    pub clip: &'a ClipBounds,
    pub buf_bounds: &'a ClipBounds,
    pub terminal_bg: Option<Color>,
}

/// Fast cell drawing with pre-computed clip bounds.
/// Use this in loops where bounds are computed once before the loop.
#[inline]
pub(crate) fn draw_cell(
    buf: &mut Buffer,
    x: i32,
    y: i32,
    symbol: &str,
    style: RStyle,
    clip: DrawCellClip<'_>,
) {
    if !clip.clip.contains(x, y) || !clip.buf_bounds.contains(x, y) {
        return;
    }
    let width = glyph_width(symbol).max(1);
    if x + i32::from(width) > clip.clip.max_x.min(clip.buf_bounds.max_x) {
        return;
    }
    let (x, y) = (x as u16, y as u16);
    buf.put(x, y, symbol, width, style);
    // Keep the fill on every covered column without replacing the continuation.
    for offset in 1..width {
        buf[(x + offset, y)].set_style(style);
    }
}

pub(super) fn resolve_style_for_cell(
    style: Style,
    cell: &Cell,
    terminal_bg: Option<Color>,
) -> RStyle {
    let style = finalize_style(style, terminal_bg, ContrastPolicy::Off);
    let mut out = to_cell_style_with_terminal_bg(style, terminal_bg);
    let cell_bg = if cell.bg == RColor::Reset {
        terminal_bg.map(to_cell_color).unwrap_or(RColor::Reset)
    } else {
        cell.bg
    };

    if let Some(bg) = style.bg {
        if bg.is_backdrop_sentinel() {
            out.blends_background = true;
            out.bg = if cell_bg == RColor::Reset {
                None
            } else {
                Some(cell_bg)
            };
        } else if bg.is_transparent_paint() {
            out.bg = None;
        } else if !bg.is_opaque() {
            out.bg = blend_paint_over_cell(bg, cell_bg);
        }
    }

    if let Some(fg) = style.fg {
        if fg.is_backdrop_sentinel() || fg.is_transparent_paint() {
            out.fg = None;
        } else if !fg.is_opaque() {
            let backdrop = out
                .bg
                .or_else(|| (cell_bg != RColor::Reset).then_some(cell_bg));
            out.fg = backdrop.and_then(|bg| blend_paint_over_cell(fg, bg));
        }
    }

    if let Some(underline) = style.underline_color
        && !underline.is_opaque()
    {
        let backdrop = out
            .bg
            .or_else(|| (cell_bg != RColor::Reset).then_some(cell_bg));
        out.underline_color = backdrop.and_then(|bg| blend_paint_over_cell(underline, bg));
    }

    out
}

/// Draw a cell from a lipan Style, blending alpha paint against the existing cell.
#[inline]
pub(crate) fn draw_cell_styled(
    buf: &mut Buffer,
    x: i32,
    y: i32,
    symbol: &str,
    style: Style,
    ctx: DrawCellStyledCtx<'_>,
) {
    if !ctx.clip.contains(x, y) || !ctx.buf_bounds.contains(x, y) {
        return;
    }
    let width = glyph_width(symbol).max(1);
    if x + i32::from(width) <= ctx.clip.max_x {
        let (x, y) = (x as u16, y as u16);
        let style = resolve_style_for_cell(style, &buf[(x, y)], ctx.terminal_bg);
        buf.put(x, y, symbol, width, style);
    }
}

/// Draw a cell with optional clip rect. Computes bounds per-call.
/// For loops, prefer `draw_cell` with pre-computed `ClipBounds`.
pub(crate) fn draw_cell_clipped(
    buf: &mut Buffer,
    x: i32,
    y: i32,
    symbol: &str,
    style: RStyle,
    clip_rect: Option<Rect>,
) {
    let clip = clip_rect
        .map(ClipBounds::from_rect)
        .unwrap_or_else(ClipBounds::unbounded);
    let buf_bounds = ClipBounds::from_rrect(buf.area());

    draw_cell(
        buf,
        x,
        y,
        symbol,
        style,
        DrawCellClip {
            clip: &clip,
            buf_bounds: &buf_bounds,
        },
    );
}

pub(crate) fn fill_rect_clipped_style(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    style: Style,
    clip_rect: Option<Rect>,
    terminal_bg: Option<Color>,
) {
    if !style_paints_bg(style) {
        return;
    }

    let mut draw_rect = rect;
    if let Some(clip) = clip_rect {
        draw_rect = draw_rect.intersection(&clip);
    }
    if draw_rect.is_empty() {
        return;
    }

    let buf_area = f.area();
    let intersection = buf_area.intersection(to_buffer_rect(draw_rect));
    if intersection.width == 0 || intersection.height == 0 {
        return;
    }

    if !style_has_alpha_paint(style) {
        let resolved = to_cell_style_with_terminal_bg(style, terminal_bg);
        if resolved.bg.is_some() {
            f.fill_blank(intersection, resolved);
        }
        return;
    }

    let buf = f.buffer_mut();
    for y in intersection.y..intersection.bottom() {
        buf.clear_crossing_glyphs(intersection, y);
        for x in intersection.x..intersection.right() {
            let cell = &mut buf[(x, y)];
            let resolved = resolve_style_for_cell(style, cell, terminal_bg);
            let solid = cell.solid_background;
            cell.reset();
            cell.set_style(resolved);
            cell.solid_background = solid && resolved.blends_background;
        }
    }
}

pub(crate) fn clear_fg_preserve_bg_clipped(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    clip_rect: Option<Rect>,
) {
    let mut draw_rect = rect;
    if let Some(clip) = clip_rect {
        draw_rect = draw_rect.intersection(&clip);
    }

    let area = f.area().intersection(to_buffer_rect(draw_rect));
    if area.is_empty() {
        return;
    }

    let buf = f.buffer_mut();
    for y in area.y..area.bottom() {
        buf.clear_crossing_glyphs(area, y);
        for x in area.x..area.right() {
            let cell = &mut buf[(x, y)];
            cell.set_symbol(" ");
            cell.fg = RColor::Reset;
            clear_modifiers(cell);
            cell.underline_color = RColor::Reset;
            buf.set_output(x, y, crate::render::buffer::Output::Normal);
        }
    }
}

/// Copy of the buffer cells under a rectangle, taken before a subtree paints over them.
///
/// Translucent `Animated` layers composite over it, and effect scopes hand it to effects that
/// read their backdrop (see [`crate::style::CellEffect::uses_backdrop`]).
pub(crate) struct BufferSnapshot {
    rect: RRect,
    cells: Vec<EffectCell>,
}

impl BufferSnapshot {
    pub(crate) fn rect(&self) -> RRect {
        self.rect
    }

    pub(crate) fn cell(&self, index: usize) -> &Cell {
        &self.cells[index].0
    }

    pub(crate) fn cell_at(&self, x: u16, y: u16) -> Option<&Cell> {
        self.effect_cell_at(x, y).map(|cell| &cell.0)
    }

    /// The saved cell at `(x, y)`, as an effect reads its backdrop.
    pub(crate) fn effect_cell_at(&self, x: u16, y: u16) -> Option<&EffectCell> {
        if x < self.rect.x
            || y < self.rect.y
            || x >= self.rect.x.saturating_add(self.rect.width)
            || y >= self.rect.y.saturating_add(self.rect.height)
        {
            return None;
        }

        let dx = x.saturating_sub(self.rect.x) as usize;
        let dy = y.saturating_sub(self.rect.y) as usize;
        let index = dy
            .saturating_mul(self.rect.width as usize)
            .saturating_add(dx);
        self.cells.get(index)
    }
}

pub(crate) fn snapshot_buffer_rect(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    clip_rect: Option<Rect>,
) -> Option<BufferSnapshot> {
    let mut draw_rect = rect;
    if let Some(clip) = clip_rect {
        draw_rect = draw_rect.intersection(&clip);
    }
    if draw_rect.is_empty() {
        return None;
    }

    let r_rect = to_buffer_rect(draw_rect);
    let intersection = f.area().intersection(r_rect);
    if intersection.width == 0 || intersection.height == 0 {
        return None;
    }

    let buf = f.buffer_mut();
    let mut cells = Vec::with_capacity(intersection.width as usize * intersection.height as usize);
    for y in intersection.y..intersection.y + intersection.height {
        for x in intersection.x..intersection.x + intersection.width {
            cells.push(EffectCell(buf.cell((x, y)).cloned().unwrap_or(Cell::EMPTY)));
        }
    }

    Some(BufferSnapshot {
        rect: intersection,
        cells,
    })
}
