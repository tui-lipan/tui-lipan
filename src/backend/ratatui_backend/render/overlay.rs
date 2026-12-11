use crate::render::buffer::Cell as BufferCell;
use crate::render::primitives::Block;
use crate::render::style::Color as RColor;

use crate::backend::ratatui_backend::cell_extras::{
    is_undecorated_for_terminal, same_terminal_decoration,
};
use crate::backend::ratatui_backend::common::{
    BufferSnapshot, apply_effect_style_clipped, blend_paint_over_ratatui, from_ratatui_color,
    paint_to_ratatui_bg, preserve_palette_blend, resolve_host_palette_color, to_ratatui_color,
    to_ratatui_rect,
};
use crate::core::node::NodeKind;
use crate::style::{Color, ColorTransform, Paint, Rect, Style};

use super::RenderState;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayClearRestoreMode {
    PreserveForeground,
    PreserveBackgroundOnly,
    /// The root paints the terminal background itself, so nothing beneath shows through.
    Opaque,
}

pub(super) fn scale_transform_for_opacity(
    transform: ColorTransform,
    overlay_opacity: f32,
) -> ColorTransform {
    let overlay_opacity = overlay_opacity.clamp(0.0, 1.0);
    // Scaled from the value painting now: a late-bound strength is resolved here, in the draw.
    let amount = transform.amount().resolved();
    match transform {
        ColorTransform::Dim(_)
        | ColorTransform::Lighten(_)
        | ColorTransform::Elevate(_)
        | ColorTransform::Tint(..) => transform.with_amount(amount * overlay_opacity),
        ColorTransform::Opacity(_) | ColorTransform::OpacityToward { .. } => {
            let washout = (1.0 - amount).clamp(0.0, 1.0) * overlay_opacity;
            transform.with_amount(1.0 - washout)
        }
    }
}

pub(crate) fn clip_overlay_clear_rect(
    content_rect: Rect,
    overlay_rect: Rect,
) -> crate::render::layout::Rect {
    let absolute_overlay_rect = Rect {
        x: content_rect.x.saturating_add(overlay_rect.x),
        y: content_rect.y.saturating_add(overlay_rect.y),
        w: overlay_rect.w,
        h: overlay_rect.h,
    };
    to_ratatui_rect(absolute_overlay_rect.intersection(&content_rect))
}

/// Partition `base \ union(holes)` into disjoint non-empty rectangles.
pub(crate) fn subtract_rects(base: Rect, holes: &[Rect]) -> Vec<Rect> {
    if base.is_empty() {
        return Vec::new();
    }
    if holes.is_empty() {
        return vec![base];
    }
    let mut pieces = vec![base];
    for hole in holes {
        if hole.is_empty() || pieces.is_empty() {
            continue;
        }
        let mut next = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let cut = piece.intersection(hole);
            if cut.is_empty() {
                next.push(piece);
                continue;
            }
            let px1 = i32::from(piece.x);
            let py1 = i32::from(piece.y);
            let px2 = px1 + i32::from(piece.w);
            let py2 = py1 + i32::from(piece.h);
            let cx1 = i32::from(cut.x);
            let cy1 = i32::from(cut.y);
            let cx2 = cx1 + i32::from(cut.w);
            let cy2 = cy1 + i32::from(cut.h);

            if cy1 > py1 {
                next.push(Rect {
                    x: piece.x,
                    y: piece.y,
                    w: piece.w,
                    h: (cy1 - py1) as u16,
                });
            }
            if cy2 < py2 {
                next.push(Rect {
                    x: piece.x,
                    y: cy2 as i16,
                    w: piece.w,
                    h: (py2 - cy2) as u16,
                });
            }
            if cx1 > px1 {
                next.push(Rect {
                    x: piece.x,
                    y: cut.y,
                    w: (cx1 - px1) as u16,
                    h: cut.h,
                });
            }
            if cx2 < px2 {
                next.push(Rect {
                    x: cx2 as i16,
                    y: cut.y,
                    w: (px2 - cx2) as u16,
                    h: cut.h,
                });
            }
        }
        pieces = next;
    }
    pieces
}

pub(crate) fn render_overlay_backdrop(
    state: &mut RenderState<'_, '_, '_>,
    content_rect: Rect,
    style: Style,
    overlay_opacity: f32,
    spotlight_rects: &[Rect],
) {
    if style.is_empty() || overlay_opacity <= 0.0 {
        return;
    }
    let regions = subtract_rects(content_rect, spotlight_rects);
    if regions.is_empty() {
        return;
    }
    #[cfg(feature = "image")]
    let placeholders: Vec<_> = regions
        .iter()
        .flat_map(|&region| kitty_placeholder_foregrounds(state.f, region))
        .collect();
    for region in regions {
        paint_overlay_backdrop(state, region, style, overlay_opacity);
    }
    #[cfg(feature = "image")]
    restore_kitty_placeholder_foregrounds(state.f, placeholders);
}

/// The Unicode placeholder a Kitty virtual placement is drawn with.
#[cfg(feature = "image")]
const KITTY_PLACEHOLDER: char = '\u{10EEEE}';

/// Foregrounds of the Kitty placeholder cells in `rect`.
///
/// A placeholder cell's foreground is not a color: the host reads the image id out of it. A
/// backdrop that tints foregrounds would point the cell at another image, or at none. The image's
/// own pixels are dimmed before they are encoded instead.
#[cfg(feature = "image")]
pub(crate) fn kitty_placeholder_foregrounds(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
) -> Vec<(crate::render::layout::Position, RColor)> {
    let area = f.area().intersection(to_ratatui_rect(rect));
    let buf = f.buffer_mut();
    let mut placeholders = Vec::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            // Every cell under the pass is visited, every frame, and almost none is a placeholder.
            // The length test turns the common one-byte cell away before the substring search.
            if let Some(cell) = buf.cell((x, y))
                && cell.symbol().len() >= KITTY_PLACEHOLDER.len_utf8()
                && cell.symbol().contains(KITTY_PLACEHOLDER)
            {
                placeholders.push((crate::render::layout::Position::new(x, y), cell.fg));
            }
        }
    }
    placeholders
}

/// Put back the foregrounds [`kitty_placeholder_foregrounds`] recorded, on the cells that are
/// still placeholders.
#[cfg(feature = "image")]
pub(crate) fn restore_kitty_placeholder_foregrounds(
    f: &mut crate::render::Frame<'_>,
    placeholders: Vec<(crate::render::layout::Position, RColor)>,
) {
    let buf = f.buffer_mut();
    for (position, fg) in placeholders {
        if let Some(cell) = buf.cell_mut(position)
            && cell.symbol().contains(KITTY_PLACEHOLDER)
        {
            cell.fg = fg;
        }
    }
}

fn paint_overlay_backdrop(
    state: &mut RenderState<'_, '_, '_>,
    content_rect: Rect,
    style: Style,
    overlay_opacity: f32,
) {
    if overlay_opacity >= 1.0 {
        if let Some(paint) = style.bg
            && let Some(bg) =
                paint_to_ratatui_bg(paint, state.ctx.terminal_bg.map(from_ratatui_color))
        {
            let block_area = to_ratatui_rect(content_rect).intersection(state.content);
            if !block_area.is_empty() {
                let mut fill = crate::render::style::Style::default().bg(bg);
                fill.blends_background = !paint.is_opaque();
                let block = Block::default().style(fill);
                state.f.render_widget(block, block_area);
            }
        }
        apply_effect_style_clipped(state.f, content_rect, style, None, state.ctx.terminal_bg);
        return;
    }

    if let Some(bg) = style.bg
        && !bg.is_transparent_paint()
        && !bg.is_backdrop_sentinel()
    {
        apply_effect_style_clipped(
            state.f,
            content_rect,
            Style::new().transform_bg(ColorTransform::tint(bg.color(), overlay_opacity)),
            None,
            state.ctx.terminal_bg,
        );
    }
    if let Some(fg) = style.fg
        && !fg.is_transparent_paint()
        && !fg.is_backdrop_sentinel()
    {
        apply_effect_style_clipped(
            state.f,
            content_rect,
            Style::new().transform_fg(ColorTransform::tint(fg.color(), overlay_opacity)),
            None,
            state.ctx.terminal_bg,
        );
    }

    let mut effect_style = style;
    effect_style.fg = None;
    effect_style.bg = None;
    effect_style.fg_transform = effect_style
        .fg_transform
        .map(|transform| scale_transform_for_opacity(transform, overlay_opacity));
    effect_style.bg_transform = effect_style
        .bg_transform
        .map(|transform| scale_transform_for_opacity(transform, overlay_opacity));
    effect_style.dim_amount = effect_style
        .dim_amount
        .map(|amount| amount * overlay_opacity);
    effect_style.tint = effect_style
        .tint
        .map(|(color, alpha)| (color, alpha * overlay_opacity));
    apply_effect_style_clipped(
        state.f,
        content_rect,
        effect_style,
        None,
        state.ctx.terminal_bg,
    );
}
pub(crate) fn is_clear_equivalent(cell: &BufferCell) -> bool {
    cell.symbol() == " " && cell.bg == RColor::Reset && is_undecorated_for_terminal(cell)
}

pub(crate) fn composite_overlay_opacity(
    f: &mut crate::render::Frame<'_>,
    rect: crate::render::layout::Rect,
    underlay: &[BufferCell],
    terminal_bg: Option<RColor>,
    opacity: f32,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    let buf = f.buffer_mut();
    for dy in 0..rect.height {
        for dx in 0..rect.width {
            let index = dy as usize * rect.width as usize + dx as usize;
            let Some(saved) = underlay.get(index) else {
                continue;
            };
            let Some(cell) = buf.cell_mut((rect.x + dx, rect.y + dy)) else {
                continue;
            };

            if opacity <= f32::EPSILON {
                *cell = saved.clone();
                continue;
            }
            if opacity < 1.0 {
                cell.solid_background |= saved.solid_background;
            }
            if cells_match(cell, saved) {
                continue;
            }

            let source_fallback = non_reset(saved.bg).or(terminal_bg);
            let (bg, bg_dim) =
                blend_ratatui_toward(cell.bg, saved.bg, source_fallback, terminal_bg, opacity);
            cell.bg = bg;

            let fg_target = non_reset(cell.bg)
                .or_else(|| non_reset(saved.bg))
                .or(terminal_bg);
            let (fg, fg_dim) = blend_ratatui_toward(
                cell.fg,
                fg_target.unwrap_or(RColor::Reset),
                None,
                terminal_bg,
                opacity,
            );
            cell.fg = fg;
            if bg_dim || fg_dim {
                cell.modifier.insert(crate::render::style::Modifier::DIM);
            }
        }
    }
}

fn cells_match(cell: &BufferCell, saved: &BufferCell) -> bool {
    cell.symbol() == saved.symbol()
        && cell.fg == saved.fg
        && cell.bg == saved.bg
        && same_terminal_decoration(cell, saved)
}

fn non_reset(color: RColor) -> Option<RColor> {
    (color != RColor::Reset).then_some(color)
}

/// Blend `source` toward `target` by `1.0 - opacity`, returning the resolved color and whether
/// the cell should gain `DIM`. Palette colors stay on-palette so the terminal palette remains in
/// control.
pub(crate) fn blend_ratatui_toward(
    source: RColor,
    target: RColor,
    source_fallback: Option<RColor>,
    target_fallback: Option<RColor>,
    opacity: f32,
) -> (RColor, bool) {
    if source == RColor::Reset && source_fallback.is_none() {
        return (source, false);
    }
    let source = non_reset(source).or(source_fallback).unwrap_or(source);
    let Some(target) = non_reset(target).or(target_fallback) else {
        // The terminal owns the concrete color behind Reset, so RGB interpolation is impossible.
        // DIM is the terminal-native opacity fallback and keeps palette semantics intact.
        return (source, opacity < 1.0 && source != RColor::Reset);
    };
    if source == target {
        return (source, false);
    }

    let src = resolve_host_palette_color(from_ratatui_color(source));
    let target = resolve_host_palette_color(from_ratatui_color(target));
    let result = src.blend_toward(target, 1.0 - opacity);
    if let Some(darkened) = preserve_palette_blend(src, result) {
        return (source, darkened);
    }
    (to_ratatui_color(result), false)
}

pub(crate) fn restore_fully_transparent_animated(
    f: &mut crate::render::Frame<'_>,
    snapshot: BufferSnapshot,
    fg_only: bool,
) {
    let buf = f.buffer_mut();
    for dy in 0..snapshot.rect().height {
        for dx in 0..snapshot.rect().width {
            let index = dy as usize * snapshot.rect().width as usize + dx as usize;
            let saved = snapshot.cell(index);
            let x = snapshot.rect().x + dx;
            let y = snapshot.rect().y + dy;
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };

            if fg_only {
                let rendered_bg = (cell.bg, cell.solid_background);
                *cell = saved.clone();
                if rendered_bg.0 != RColor::Reset {
                    (cell.bg, cell.solid_background) = rendered_bg;
                }
            } else {
                *cell = saved.clone();
            }
        }
    }
}

/// The background paint declared by an overlay's own root node, before resolution.
/// The node whose style describes an overlay's surface: its root, or the content inside a
/// wrapping `Animated` root, which moves the overlay without painting a surface of its own.
pub(crate) fn overlay_surface_node(
    tree: &crate::core::node::NodeTree,
    id: crate::core::node::NodeId,
) -> &crate::core::node::Node {
    let node = tree.node(id);
    match (&node.kind, node.children.as_slice()) {
        (NodeKind::Animated(_), [child]) if tree.is_valid(*child) => tree.node(*child),
        _ => node,
    }
}

fn overlay_root_bg(node: &crate::core::node::Node) -> Option<Paint> {
    match &node.kind {
        NodeKind::Frame(frame) => frame.style.bg,
        NodeKind::Center(center) => center.style.bg,
        NodeKind::CenterPin(center) => center.style.bg,
        NodeKind::StatusBarLayout(layout) => layout.style.bg,
        NodeKind::ZStack(stack) => stack.style.bg,
        NodeKind::VStack(stack) => stack.props.style.bg,
        NodeKind::HStack(stack) => stack.props.style.bg,
        NodeKind::Grid(grid) => grid.props.style.bg,
        NodeKind::Flow(flow) => flow.style.bg,
        NodeKind::Animated(_) => None,
        _ => None,
    }
}

/// The translucent surface an overlay paints over the content it covers, if it declared one.
///
/// An overlay is drawn onto a cleared region, so the alpha flattening that happens while its
/// subtree renders has nothing to blend with and falls back to one flat backdrop. That turns a
/// translucent panel into a single opaque colour and throws away the variation underneath, which
/// is the whole point of making it translucent. Reporting the paint here lets the overlay loop
/// redo the blend per cell against what was actually there - see
/// [`composite_overlay_surface_alpha`].
pub(crate) fn overlay_surface_alpha(node: &crate::core::node::Node) -> Option<Paint> {
    let bg = overlay_root_bg(node)?;
    matches!(bg, Paint::Alpha { alpha, .. } if alpha < 255).then_some(bg)
}

/// Re-blend an overlay's translucent background against the cells it covers.
///
/// `underlay` is the pre-clear snapshot, so each cell blends with the colour that was genuinely
/// beneath it: three differently coloured rows stay three colours, shifted toward the surface
/// rather than replaced by it.
///
/// Only cells still holding the flat colour the subtree painted are touched. A child that set its
/// own background renders a different colour and is left alone, so this cannot repaint content
/// layered on top of the surface.
pub(crate) fn composite_overlay_surface_alpha(
    f: &mut crate::render::Frame<'_>,
    rect: crate::render::layout::Rect,
    underlay: &[BufferCell],
    terminal_bg: Option<RColor>,
    surface: Paint,
) {
    let Some(flattened) = paint_to_ratatui_bg(surface, terminal_bg.map(from_ratatui_color)) else {
        return;
    };
    let buf = f.buffer_mut();
    for dy in 0..rect.height {
        for dx in 0..rect.width {
            let index = dy as usize * rect.width as usize + dx as usize;
            let Some(saved) = underlay.get(index) else {
                continue;
            };
            let Some(cell) = buf.cell_mut((rect.x + dx, rect.y + dy)) else {
                continue;
            };
            if cell.bg != flattened {
                continue;
            }
            if let Some(blended) = blend_paint_over_ratatui(surface, saved.bg) {
                cell.bg = blended;
                cell.solid_background |= saved.solid_background;
            }
        }
    }
}

pub(crate) fn overlay_clear_restore_mode(
    node: &crate::core::node::Node,
) -> OverlayClearRestoreMode {
    match overlay_root_bg(node) {
        Some(paint) if paint.is_transparent_sentinel() => {
            OverlayClearRestoreMode::PreserveForeground
        }
        Some(Paint::Solid(Color::Reset)) => OverlayClearRestoreMode::Opaque,
        _ => OverlayClearRestoreMode::PreserveBackgroundOnly,
    }
}

#[cfg(all(test, feature = "image"))]
mod tests {
    use crate::backend::terminal::Terminal;
    use crate::backend::terminal::TestBackend;

    use super::*;

    /// A backdrop tint must not reach the foreground a Kitty placeholder names its image with,
    /// while the cells beside it still dim.
    #[test]
    fn a_backdrop_keeps_the_image_id_in_kitty_placeholder_cells() {
        let id = RColor::Rgb(0, 0, 8);
        let text = RColor::Rgb(200, 200, 200);
        let rect = Rect {
            x: 0,
            y: 0,
            w: 2,
            h: 1,
        };
        let mut terminal = Terminal::new(TestBackend::new(2, 1)).expect("terminal");
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                buf[(0, 0)].set_symbol("\u{10EEEE}\u{305}").set_fg(id);
                buf[(1, 0)].set_symbol("x").set_fg(text);

                let placeholders = kitty_placeholder_foregrounds(f, rect);
                apply_effect_style_clipped(
                    f,
                    rect,
                    Style::new().tint_by(crate::style::Color::rgb(0, 0, 0), 0.5),
                    None,
                    None,
                );
                restore_kitty_placeholder_foregrounds(f, placeholders);

                let buf = f.buffer_mut();
                assert_eq!(buf[(0, 0)].fg, id, "the placeholder still names its image");
                assert_ne!(buf[(1, 0)].fg, text, "ordinary text still dims");
            })
            .expect("draw");
    }
}
