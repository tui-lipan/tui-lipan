use crate::render::buffer::{Buffer, Cell};
use crate::render::layout::Alignment;
use crate::render::symbols::is_box_drawing_symbol;
use crate::render::text::{Line, Span};

use crate::render::common::{
    ClipBounds, border_horizontal_char, clear_fg_preserve_bg_clipped, fill_rect_clipped_style,
    render_line_clipped, style_has_alpha_paint, style_paints_bg, style_uses_backdrop_bg,
    to_buffer_rect, to_cell_color, to_cell_style, to_cell_style_with_terminal_bg, truncate_spans,
};
use crate::render::renderers::frame::utils::build_tabs_line;
use crate::style::{Color, Edge, Paint, Rect, Style};
use crate::widgets::TabEdge;
use crate::widgets::internal::{
    FrameGeometry, FrameLabelEdge, FrameLabelSlot, FrameLabelTarget, FrameProps, LabelAlignment,
    LaidOutLabelPiece, LaidOutLabelSlot, layout_plain_label_row, layout_tabs_label_row,
    resolve_label_span_style,
};
use crate::widgets::{BorderLabels, FrameLabel};
use crate::widgets::{BorderMergeMode, DecorationGlyph, DecorationPlacement, EdgeDecoration};

pub(crate) struct FrameRenderCtx {
    pub active: bool,
    pub is_hovered: bool,
    pub hovered_label: Option<FrameLabelTarget>,
    pub clip_rect: Option<Rect>,
    pub terminal_bg: Option<Color>,
}

struct BorderCellDraw<'a> {
    glyph: Cell,
    gradient: Option<(i32, &'a [Color])>,
    style: crate::render::style::Style,
    clip: &'a ClipBounds,
    buf_bounds: &'a ClipBounds,
    border_merge_mode: BorderMergeMode,
    /// When true, Fuzzy/Exact may keep non-box glyphs (neighbor border titles) on this seam.
    /// Computed from the buffer *before* this frame paints its own border, so overlaying a
    /// modal/frame over ordinary content still replaces those cells.
    preserve_titles: bool,
    /// An opaque interior can still hold the previous painter's cells.
    pending_interior: Option<&'a ClipBounds>,
    /// Cells outside a region repaint hold stale content, not neighbors.
    current: &'a ClipBounds,
}

struct CapDraw<'a> {
    style: crate::render::style::Style,
    clip: &'a ClipBounds,
    buf_bounds: &'a ClipBounds,
    is_start: bool,
    border_merge_mode: BorderMergeMode,
}

pub(crate) fn render_frame(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    geometry: &FrameGeometry,
    ctx: FrameRenderCtx,
) {
    let body_rect = geometry.body_rect;

    let transparent_decoration_bg_snapshot =
        snapshot_transparent_decoration_backgrounds(f, props, geometry, &ctx);

    if props.border {
        render_border_frame(f, props, geometry, &ctx);
    } else {
        render_plain_frame(f, props, body_rect, &ctx);
        render_plain_frame_header(f, props, geometry, &ctx);
        render_plain_frame_footer(f, props, geometry, &ctx);
    }

    render_frame_decorations(f, props, geometry, &ctx);

    restore_decoration_backgrounds(f, &transparent_decoration_bg_snapshot, ctx.clip_rect);
}

fn render_plain_frame_header(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    geometry: &FrameGeometry,
    ctx: &FrameRenderCtx,
) {
    let Some(header_rect) = geometry.header_labels_rect else {
        return;
    };
    let (block_style, _) = resolve_block_style(props, ctx.active, ctx.is_hovered);
    render_border_labels(
        f.buffer_mut(),
        &BorderLabelsRender {
            edge: FrameLabelEdge::Header,
            x: header_rect.x as i32,
            y: header_rect.y as i32,
            width: header_rect.w as i32,
            labels: &props.header,
            block_style,
            active: ctx.active,
            hovered_label: ctx.hovered_label,
            fill_char: " ",
            clip_rect: ctx.clip_rect,
            terminal_bg: ctx.terminal_bg,
        },
    );
}

#[derive(Clone, Debug)]
struct DecorationBackgroundSnapshot {
    rect: Rect,
    colors: Vec<(crate::render::style::Color, bool)>,
}

fn snapshot_transparent_decoration_backgrounds(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    geometry: &FrameGeometry,
    ctx: &FrameRenderCtx,
) -> Vec<DecorationBackgroundSnapshot> {
    if props.decorations.is_empty() {
        return Vec::new();
    }

    let content_rect = geometry.content_rect;
    let mut outside_offsets = crate::style::Padding::default();
    let mut snapshots = Vec::new();
    let buf = f.buffer_mut();
    let bounds = ClipBounds::from_rrect(buf.area());

    for decoration in &props.decorations {
        let style = resolve_edge_decoration_style(decoration, ctx.active, ctx.is_hovered);
        if !matches!(style.bg, Some(bg) if bg.is_transparent_sentinel()) {
            continue;
        }

        let mut band_rect = match decoration.placement {
            DecorationPlacement::Outside => {
                decoration_band_outside(geometry.outer_rect, decoration, &mut outside_offsets)
            }
            DecorationPlacement::Border => {
                decoration_band_border(geometry.outer_rect, geometry.body_rect, decoration)
            }
            DecorationPlacement::Inside => decoration_band_on_rect(content_rect, decoration),
        };

        if let Some(clip) = ctx.clip_rect {
            band_rect = band_rect.intersection(&clip);
        }
        if band_rect.is_empty() {
            continue;
        }

        let mut colors = Vec::with_capacity(band_rect.w as usize * band_rect.h as usize);
        for y in band_rect.y..band_rect.y.saturating_add(band_rect.h as i16) {
            for x in band_rect.x..band_rect.x.saturating_add(band_rect.w as i16) {
                if !bounds.contains(x as i32, y as i32) {
                    colors.push((crate::render::style::Color::Reset, false));
                    continue;
                }
                let color = buf
                    .cell((x as u16, y as u16))
                    .map(|cell| (cell.bg, cell.solid_background))
                    .unwrap_or_default();
                colors.push(color);
            }
        }
        snapshots.push(DecorationBackgroundSnapshot {
            rect: band_rect,
            colors,
        });
    }

    snapshots
}

fn restore_decoration_backgrounds(
    f: &mut crate::render::Frame<'_>,
    snapshots: &[DecorationBackgroundSnapshot],
    clip_rect: Option<Rect>,
) {
    if snapshots.is_empty() {
        return;
    }

    let buf = f.buffer_mut();
    let bounds = ClipBounds::from_rrect(buf.area());
    for snapshot in snapshots {
        let mut rect = snapshot.rect;
        if let Some(clip) = clip_rect {
            rect = rect.intersection(&clip);
        }
        if rect.is_empty() {
            continue;
        }

        let mut i = 0usize;
        for y in snapshot.rect.y..snapshot.rect.y.saturating_add(snapshot.rect.h as i16) {
            for x in snapshot.rect.x..snapshot.rect.x.saturating_add(snapshot.rect.w as i16) {
                let saved_bg = snapshot.colors[i];
                i += 1;
                if !rect.contains(x, y) || !bounds.contains(x as i32, y as i32) {
                    continue;
                }
                if let Some(cell) = buf.cell_mut((x as u16, y as u16)) {
                    (cell.bg, cell.solid_background) = saved_bg;
                }
            }
        }
    }
}

fn render_frame_decorations(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    geometry: &FrameGeometry,
    ctx: &FrameRenderCtx,
) {
    if props.decorations.is_empty() {
        return;
    }

    let content_rect = geometry.content_rect;

    let buf = f.buffer_mut();
    let clip = ctx
        .clip_rect
        .map(ClipBounds::from_rect)
        .unwrap_or_else(ClipBounds::unbounded);
    let buf_bounds = ClipBounds::from_rrect(buf.area());

    let mut outside_offsets = crate::style::Padding::default();

    for decoration in &props.decorations {
        let band_rect = match decoration.placement {
            DecorationPlacement::Outside => {
                decoration_band_outside(geometry.outer_rect, decoration, &mut outside_offsets)
            }
            DecorationPlacement::Border => {
                decoration_band_border(geometry.outer_rect, geometry.body_rect, decoration)
            }
            DecorationPlacement::Inside => decoration_band_on_rect(content_rect, decoration),
        };

        if band_rect.w == 0 || band_rect.h == 0 {
            continue;
        }

        let decoration_merge_mode =
            if props.border && matches!(decoration.placement, DecorationPlacement::Border) {
                props.border_merge_mode
            } else {
                BorderMergeMode::Replace
            };

        let style = resolve_edge_decoration_style(decoration, ctx.active, ctx.is_hovered);
        let rstyle = to_cell_style_with_terminal_bg(style, ctx.terminal_bg);
        let symbol = decoration.glyph.resolve(decoration.edge).to_string();
        draw_symbol_rect(
            buf,
            band_rect,
            &symbol,
            rstyle,
            &clip,
            &buf_bounds,
            decoration_merge_mode,
        );

        if let Some(cap) = decoration.cap_start {
            draw_cap(
                buf,
                band_rect,
                decoration.edge,
                cap,
                &CapDraw {
                    style: rstyle,
                    clip: &clip,
                    buf_bounds: &buf_bounds,
                    is_start: true,
                    border_merge_mode: decoration_merge_mode,
                },
            );
        }
        if let Some(cap) = decoration.cap_end {
            draw_cap(
                buf,
                band_rect,
                decoration.edge,
                cap,
                &CapDraw {
                    style: rstyle,
                    clip: &clip,
                    buf_bounds: &buf_bounds,
                    is_start: false,
                    border_merge_mode: decoration_merge_mode,
                },
            );
        }
    }
}

fn draw_cap(
    buf: &mut Buffer,
    band: Rect,
    edge: crate::style::Edge,
    glyph: DecorationGlyph,
    draw: &CapDraw<'_>,
) {
    if band.w == 0 || band.h == 0 {
        return;
    }
    let symbol = glyph.resolve(edge).to_string();
    let cap_rect = match edge {
        Edge::Left | Edge::Right => {
            let y = if draw.is_start {
                band.y
            } else {
                band.y.saturating_add(band.h as i16).saturating_sub(1)
            };
            Rect {
                x: band.x,
                y,
                w: band.w,
                h: 1,
            }
        }
        Edge::Top | Edge::Bottom => {
            let x = if draw.is_start {
                band.x
            } else {
                band.x.saturating_add(band.w as i16).saturating_sub(1)
            };
            Rect {
                x,
                y: band.y,
                w: 1,
                h: band.h,
            }
        }
    };
    draw_symbol_rect(
        buf,
        cap_rect,
        &symbol,
        draw.style,
        draw.clip,
        draw.buf_bounds,
        draw.border_merge_mode,
    );
}

pub(crate) fn resolve_edge_decoration_style(
    decoration: &EdgeDecoration,
    active: bool,
    is_hovered: bool,
) -> Style {
    let mut style = decoration.style;
    if is_hovered && let Some(hover_style) = decoration.hover_style {
        style = style.patch(hover_style);
    }
    if active && let Some(focus_style) = decoration.focus_style {
        style = style.patch(focus_style);
    }
    if style.fg.is_none() {
        style.fg = Some(Paint::Solid(Color::Reset));
    }
    if style.bg.is_none() {
        style.bg = Some(Paint::Solid(Color::Reset));
    }
    style
}

fn decoration_band_outside(
    rect: Rect,
    decoration: &EdgeDecoration,
    offsets: &mut crate::style::Padding,
) -> Rect {
    let thickness = decoration.thickness.max(1);
    match decoration.edge {
        Edge::Top => {
            let y = rect.y.saturating_add(offsets.top as i16);
            offsets.top = offsets.top.saturating_add(thickness);
            Rect {
                x: rect.x,
                y,
                w: rect.w,
                h: thickness.min(rect.h),
            }
        }
        Edge::Bottom => {
            let h = thickness.min(rect.h);
            let y = rect
                .y
                .saturating_add(rect.h as i16)
                .saturating_sub(h as i16)
                .saturating_sub(offsets.bottom as i16);
            offsets.bottom = offsets.bottom.saturating_add(thickness);
            Rect {
                x: rect.x,
                y,
                w: rect.w,
                h,
            }
        }
        Edge::Left => {
            let x = rect.x.saturating_add(offsets.left as i16);
            offsets.left = offsets.left.saturating_add(thickness);
            Rect {
                x,
                y: rect.y,
                w: thickness.min(rect.w),
                h: rect.h,
            }
        }
        Edge::Right => {
            let w = thickness.min(rect.w);
            let x = rect
                .x
                .saturating_add(rect.w as i16)
                .saturating_sub(w as i16)
                .saturating_sub(offsets.right as i16);
            offsets.right = offsets.right.saturating_add(thickness);
            Rect {
                x,
                y: rect.y,
                w,
                h: rect.h,
            }
        }
    }
}

fn decoration_band_on_rect(rect: Rect, decoration: &EdgeDecoration) -> Rect {
    let thickness = decoration.thickness.max(1);
    match decoration.edge {
        Edge::Top => Rect {
            x: rect.x,
            y: rect.y,
            w: rect.w,
            h: thickness.min(rect.h),
        },
        Edge::Bottom => Rect {
            x: rect.x,
            y: rect
                .y
                .saturating_add(rect.h as i16)
                .saturating_sub(thickness.min(rect.h) as i16),
            w: rect.w,
            h: thickness.min(rect.h),
        },
        Edge::Left => Rect {
            x: rect.x,
            y: rect.y,
            w: thickness.min(rect.w),
            h: rect.h,
        },
        Edge::Right => Rect {
            x: rect
                .x
                .saturating_add(rect.w as i16)
                .saturating_sub(thickness.min(rect.w) as i16),
            y: rect.y,
            w: thickness.min(rect.w),
            h: rect.h,
        },
    }
}

fn decoration_band_border(frame_rect: Rect, _body_rect: Rect, decoration: &EdgeDecoration) -> Rect {
    let thickness = decoration.thickness.max(1);
    match decoration.edge {
        Edge::Top => Rect {
            x: frame_rect.x,
            y: frame_rect.y,
            w: frame_rect.w,
            h: thickness.min(frame_rect.h),
        },
        Edge::Bottom => Rect {
            x: frame_rect.x,
            y: frame_rect
                .y
                .saturating_add(frame_rect.h as i16)
                .saturating_sub(thickness.min(frame_rect.h) as i16),
            w: frame_rect.w,
            h: thickness.min(frame_rect.h),
        },
        Edge::Left => Rect {
            x: frame_rect.x,
            y: frame_rect.y,
            w: thickness.min(frame_rect.w),
            h: frame_rect.h,
        },
        Edge::Right => Rect {
            x: frame_rect
                .x
                .saturating_add(frame_rect.w as i16)
                .saturating_sub(thickness.min(frame_rect.w) as i16),
            y: frame_rect.y,
            w: thickness.min(frame_rect.w),
            h: frame_rect.h,
        },
    }
}

fn draw_border_cell(buf: &mut Buffer, x: i32, y: i32, draw: &BorderCellDraw<'_>) {
    if !draw.clip.contains(x, y) || !draw.buf_bounds.contains(x, y) {
        return;
    }
    let pos = (x as u16, y as u16);
    let existing = buf[pos].symbol();
    if draw.border_merge_mode != BorderMergeMode::Replace
        && is_box_drawing_symbol(existing)
        && is_box_drawing_symbol(draw.glyph.symbol())
    {
        let cell = &mut buf[pos];
        crate::render::symbols::merge_symbol(cell, draw.glyph.symbol(), draw.border_merge_mode);
        set_border_style(cell, draw.style);
        return;
    }

    // Fuzzy/Exact is for composing box-drawing seams. A neighbor's border title must survive an
    // overlapping later edge: keep non-box glyphs, and keep spaces that sit next to that text
    // (the `icon  title` gap). Only when this seam already had box art before we painted - plain
    // content under a modal/frame border is still replaced. Backdrop spaces still accept borders.
    // Replace mode still overwrites so occluding frames win.
    if draw.preserve_titles
        && draw.border_merge_mode != BorderMergeMode::Replace
        && should_preserve_border_content(buf, x, y, existing, draw)
    {
        return;
    }

    let cell = &mut buf[pos];
    cell.copy_glyph_from(&draw.glyph);
    let style = match draw.gradient {
        Some((origin, colors)) => draw.style.fg(to_cell_color(colors[(x - origin) as usize])),
        None => draw.style,
    };
    set_border_style(cell, style);
}

/// Style a border cell with exactly the border's modifiers.
///
/// A border glyph replaces what the cell held, so the modifiers of that content must not leak
/// onto it. `set_style` only adds and removes the modifiers `style` names, so a `DIM` left by a
/// backdrop pass (or a `BOLD` from underlay text) would otherwise stay on the border of a dialog
/// drawn over it, and only on those cells.
fn set_border_style(cell: &mut crate::render::buffer::Cell, style: crate::render::style::Style) {
    crate::render::decorations::clear_modifiers(cell);
    cell.set_style(style);
}

fn should_preserve_border_content(
    buf: &Buffer,
    x: i32,
    y: i32,
    existing: &str,
    draw: &BorderCellDraw<'_>,
) -> bool {
    if is_box_drawing_symbol(existing) {
        return false;
    }
    if existing.is_empty() || existing == " " {
        let is_title = |col| {
            draw.current.contains(col, y)
                && !draw
                    .pending_interior
                    .is_some_and(|area| area.contains(col, y))
                && neighbor_is_border_title_content(buf, col, y)
        };
        return is_title(x - 1) || is_title(x + 1);
    }
    true
}

fn neighbor_is_border_title_content(buf: &Buffer, x: i32, y: i32) -> bool {
    if x < 0 || y < 0 {
        return false;
    }
    let Some(cell) = buf.cell((x as u16, y as u16)) else {
        return false;
    };
    let sym = cell.symbol();
    !sym.is_empty() && sym != " " && !is_box_drawing_symbol(sym)
}

fn row_has_box_drawing(buf: &Buffer, current: &ClipBounds, y: i32, x0: i32, x1: i32) -> bool {
    if y < current.min_y || y >= current.max_y {
        return false;
    }
    let lo = x0.min(x1).max(current.min_x);
    let hi = x0.max(x1).min(current.max_x - 1);
    for x in lo..=hi {
        if buf
            .cell((x as u16, y as u16))
            .is_some_and(|cell| is_box_drawing_symbol(cell.symbol()))
        {
            return true;
        }
    }
    false
}

fn col_has_box_drawing(buf: &Buffer, current: &ClipBounds, x: i32, y0: i32, y1: i32) -> bool {
    if x < current.min_x || x >= current.max_x {
        return false;
    }
    let lo = y0.min(y1).max(current.min_y);
    let hi = y0.max(y1).min(current.max_y - 1);
    for y in lo..=hi {
        if buf
            .cell((x as u16, y as u16))
            .is_some_and(|cell| is_box_drawing_symbol(cell.symbol()))
        {
            return true;
        }
    }
    false
}

fn draw_symbol_rect(
    buf: &mut Buffer,
    rect: Rect,
    symbol: &str,
    style: crate::render::style::Style,
    clip: &ClipBounds,
    buf_bounds: &ClipBounds,
    border_merge_mode: BorderMergeMode,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    let x = rect.x as i32;
    let y = rect.y as i32;
    let w = rect.w as i32;
    let h = rect.h as i32;
    let start_x = x.max(clip.min_x);
    let end_x = (x + w - 1).min(clip.max_x);
    let start_y = y.max(clip.min_y);
    let end_y = (y + h - 1).min(clip.max_y);
    let border_draw = BorderCellDraw {
        glyph: Cell::new(symbol),
        gradient: None,
        style,
        clip,
        buf_bounds,
        border_merge_mode,
        preserve_titles: false,
        pending_interior: None,
        current: buf_bounds,
    };

    for cy in start_y..=end_y {
        for cx in start_x..=end_x {
            draw_border_cell(buf, cx, cy, &border_draw);
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn resolve_label_style(
    block_style: Style,
    group: &BorderLabels,
    label: &FrameLabel,
    active: bool,
) -> Style {
    let mut style = block_style.patch(group.style);
    if let Some(label_style) = label.style {
        style = style.patch(label_style);
    }
    if active {
        if let Some(focus_style) = group.focus_style {
            style = style.patch(focus_style);
        }
        if let Some(focus_style) = label.focus_style {
            style = style.patch(focus_style);
        }
    }
    style
}

struct BorderLabelsRender<'a> {
    edge: FrameLabelEdge,
    x: i32,
    y: i32,
    width: i32,
    labels: &'a BorderLabels,
    block_style: Style,
    active: bool,
    hovered_label: Option<FrameLabelTarget>,
    fill_char: &'a str,
    clip_rect: Option<Rect>,
    terminal_bg: Option<Color>,
}

fn slot_label(labels: &BorderLabels, slot: FrameLabelSlot) -> Option<&FrameLabel> {
    match slot {
        FrameLabelSlot::Left => labels.left.as_ref(),
        FrameLabelSlot::Center => labels.center.as_ref(),
        FrameLabelSlot::Right => labels.right.as_ref(),
    }
}

fn render_laid_out_slot(
    buf: &mut Buffer,
    slot: &LaidOutLabelSlot,
    render: &BorderLabelsRender<'_>,
) {
    let Some(label) = slot_label(render.labels, slot.slot) else {
        return;
    };
    if slot.pieces.is_empty() || slot.budget == 0 {
        return;
    }

    let padding_style = to_cell_style_with_terminal_bg(render.block_style, render.terminal_bg);
    let mut spans: Vec<Span<'_>> = Vec::with_capacity(slot.pieces.len());
    for piece in &slot.pieces {
        match *piece {
            LaidOutLabelPiece::Padding { width, .. } => {
                spans.push(Span::styled(render.fill_char.repeat(width), padding_style));
            }
            LaidOutLabelPiece::Span {
                span_idx, byte_end, ..
            } => {
                let Some(src) = label.content.spans.get(span_idx) else {
                    continue;
                };
                let style = resolve_label_span_style(
                    render.block_style,
                    render.labels,
                    label,
                    slot.edge,
                    slot.slot,
                    span_idx,
                    render.active,
                    render.hovered_label,
                );
                spans.push(Span::styled(&src.content[..byte_end], to_cell_style(style)));
            }
            LaidOutLabelPiece::Ellipsis { span_idx, .. } => {
                let style = match span_idx {
                    Some(idx) => to_cell_style(resolve_label_span_style(
                        render.block_style,
                        render.labels,
                        label,
                        slot.edge,
                        slot.slot,
                        idx,
                        render.active,
                        render.hovered_label,
                    )),
                    None => spans.last().map(|s| s.style).unwrap_or_default(),
                };
                spans.push(Span::styled("…", style));
            }
        }
    }

    let line = Line::from(spans).alignment(match slot.alignment {
        LabelAlignment::Left => Alignment::Left,
        LabelAlignment::Center => Alignment::Center,
        LabelAlignment::Right => Alignment::Right,
    });
    render_line_clipped(
        buf,
        slot.x,
        slot.y,
        slot.budget as i32,
        &line,
        render.clip_rect,
    );
}

fn render_border_labels(buf: &mut Buffer, render: &BorderLabelsRender<'_>) {
    let slots =
        layout_plain_label_row(render.edge, render.labels, render.x, render.y, render.width);
    for slot in &slots {
        render_laid_out_slot(buf, slot, render);
    }
}

/// Draw the tab strip on `render`'s border line, sharing it with that line's
/// left/right labels. Returns false when this frame draws no tabs there, so
/// the caller can fall back to plain labels.
fn render_border_tabs(
    buf: &mut Buffer,
    props: &FrameProps,
    render: &BorderLabelsRender<'_>,
) -> bool {
    let Some(tabs) = build_tabs_line(
        props,
        render.labels,
        render.block_style,
        render.active,
        render.width.max(0).min(u16::MAX as i32) as u16,
    ) else {
        return false;
    };

    let laid_out =
        layout_tabs_label_row(render.edge, render.labels, render.x, render.y, render.width);
    let separator_style = to_cell_style_with_terminal_bg(render.block_style, render.terminal_bg);

    if let Some(left) = &laid_out.left {
        render_laid_out_slot(buf, left, render);
        if let Some(sep_x) = laid_out.left_separator_x {
            render_line_clipped(
                buf,
                sep_x,
                render.y,
                1,
                &Line::from(Span::styled(render.fill_char.to_owned(), separator_style)),
                render.clip_rect,
            );
        }
    }

    if laid_out.tabs_budget > 0 {
        let line = Line::from(truncate_spans(
            tabs.spans,
            laid_out.tabs_budget.min(u16::MAX as usize) as u16,
        ));
        render_line_clipped(
            buf,
            laid_out.tabs_x,
            render.y,
            laid_out.tabs_budget as i32,
            &line,
            render.clip_rect,
        );
    }

    if let Some(right) = &laid_out.right {
        if let Some(sep_x) = laid_out.right_separator_x {
            render_line_clipped(
                buf,
                sep_x,
                render.y,
                1,
                &Line::from(Span::styled(render.fill_char.to_owned(), separator_style)),
                render.clip_rect,
            );
        }
        render_laid_out_slot(buf, right, render);
    }

    true
}

pub(crate) fn resolve_block_style(
    props: &FrameProps,
    active: bool,
    is_hovered: bool,
) -> (Style, crate::style::BorderStyle) {
    let mut block_style = props.style;
    let mut border_style = props.border_style;

    if active && let Some(fbs) = props.focus_border_style() {
        border_style = fbs;
    }

    if is_hovered && let Some(hs) = props.hover_style() {
        block_style = block_style.patch(hs);
    }

    if active && let Some(fs) = props.focus_style() {
        block_style = block_style.patch(fs);
    }

    (block_style, border_style)
}

fn prepare_border_gradient(props: &FrameProps, width: usize) -> Option<Vec<Color>> {
    props
        .border_gradient
        .filter(|gradient| {
            props.border_merge_mode == BorderMergeMode::Replace
                && [Some(gradient.min), gradient.center, Some(gradient.max)]
                    .into_iter()
                    .flatten()
                    .all(|color| matches!(color, Color::Rgb(..)))
        })
        .map(|gradient| gradient.precompute(width))
}

// A label with no explicit foreground must not inherit the gradient underneath.
fn border_label_base_style(style: Style, has_gradient: bool) -> Style {
    if has_gradient && style.fg.is_none() {
        style.fg(Color::Reset)
    } else {
        style
    }
}

fn render_border_frame(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    geometry: &FrameGeometry,
    ctx: &FrameRenderCtx,
) {
    let rect = geometry.frame_rect;
    let join_overlap = geometry.join_overlap;

    if rect.w == 0 || rect.h == 0 {
        return;
    }

    if props.compact || rect.h == 1 || (props.collapsible && rect.h < 3) {
        render_compact_frame(f, props, rect, ctx);
        return;
    }

    let (block_style, border_style) = resolve_block_style(props, ctx.active, ctx.is_hovered);
    let border_rstyle = to_cell_style(block_style);

    // Fill only the interior, never the border ring: the border draw below styles those cells
    // itself, and painting over them would clobber a neighbor frame's border that this frame is
    // meant to merge with (adjacent/overlapping bordered frames sharing a seam). The inset uses
    // the unshifted border padding so a `join_frame` frame still keeps its fill inside its own
    // rect rather than bleeding into the neighbor it draws its shared border onto.
    let fill_rect = rect.inset(geometry.border_padding);
    let interior = to_buffer_rect(fill_rect);
    let current = ClipBounds::from_rrect(f.current_area());
    let mut pending_interior = None;
    let buf = if geometry.border_padding == crate::style::Padding::BORDER
        && !interior.is_empty()
        && ctx
            .clip_rect
            .is_none_or(|clip| clip.contains_rect(&fill_rect))
        && f.area().intersection(interior) == interior
        && style_paints_bg(block_style)
        && !style_has_alpha_paint(block_style)
    {
        let fill = to_cell_style_with_terminal_bg(block_style, ctx.terminal_bg);
        if fill.bg.is_some() {
            pending_interior = Some(ClipBounds::from_rrect(interior));
            f.border_buffer(interior, fill)
        } else {
            f.buffer_mut()
        }
    } else {
        if style_uses_backdrop_bg(block_style) {
            clear_fg_preserve_bg_clipped(f, fill_rect, ctx.clip_rect);
        } else if style_paints_bg(block_style) {
            fill_rect_clipped_style(f, fill_rect, block_style, ctx.clip_rect, ctx.terminal_bg);
        }
        f.buffer_mut()
    };
    let x = rect.x as i32;
    let y = rect.y as i32;
    let w = rect.w as i32;
    let h = rect.h as i32;
    let mut left = x;
    let mut top = y;
    if props.join_frame {
        if join_overlap.left {
            left = left.saturating_sub(1);
        }
        if join_overlap.top {
            top = top.saturating_sub(1);
        }
    }
    let right = x + w - 1;
    let bottom = y + h - 1;

    let set = border_style.glyphs();

    let clip = ctx
        .clip_rect
        .map(ClipBounds::from_rect)
        .unwrap_or_else(ClipBounds::unbounded);
    let buf_bounds = ClipBounds::from_rrect(buf.area());
    let border_merge_mode = props.border_merge_mode;
    // Snapshot before we paint: only preserve titles on seams that already carry a neighbor's
    // border. Detecting after our own corners land would also "preserve" plain underlay text.
    // Only this pass's cells count: a region repaint is surrounded by stale ones.
    let merging = border_merge_mode != BorderMergeMode::Replace;
    let top_preserve = merging && row_has_box_drawing(buf, &current, top, left, right);
    let bottom_preserve = merging && row_has_box_drawing(buf, &current, bottom, left, right);
    let left_preserve = merging && col_has_box_drawing(buf, &current, left, top, bottom);
    let right_preserve = merging && col_has_box_drawing(buf, &current, right, top, bottom);
    let gradient = prepare_border_gradient(props, (right - left + 1) as usize);
    // A custom edge can be a whole grapheme. Prepare it once for the run.
    let border_draw = |symbol, preserve_titles| BorderCellDraw {
        glyph: Cell::new(symbol),
        gradient: gradient.as_deref().map(|colors| (left, colors)),
        style: border_rstyle,
        clip: &clip,
        buf_bounds: &buf_bounds,
        border_merge_mode,
        preserve_titles,
        pending_interior: pending_interior.as_ref(),
        current: &current,
    };

    draw_border_cell(
        buf,
        left,
        top,
        &border_draw(set.top_left, top_preserve || left_preserve),
    );
    draw_border_cell(
        buf,
        right,
        top,
        &border_draw(set.top_right, top_preserve || right_preserve),
    );
    draw_border_cell(
        buf,
        left,
        bottom,
        &border_draw(set.bottom_left, bottom_preserve || left_preserve),
    );
    draw_border_cell(
        buf,
        right,
        bottom,
        &border_draw(set.bottom_right, bottom_preserve || right_preserve),
    );

    let start_x = (left + 1).max(clip.min_x);
    let end_x = right.min(clip.max_x);
    let top_draw = border_draw(set.top, top_preserve);
    let bottom_draw = border_draw(set.bottom, bottom_preserve);
    for cx in start_x..end_x {
        draw_border_cell(buf, cx, top, &top_draw);
        draw_border_cell(buf, cx, bottom, &bottom_draw);
    }

    let start_y = (top + 1).max(clip.min_y);
    let end_y = bottom.min(clip.max_y);
    let left_draw = border_draw(set.left, left_preserve);
    let right_draw = border_draw(set.right, right_preserve);
    for cy in start_y..end_y {
        if props.border_edges.has_left() {
            draw_border_cell(buf, left, cy, &left_draw);
        }
        if props.border_edges.has_right() {
            draw_border_cell(buf, right, cy, &right_draw);
        }
    }

    let line_width = right.saturating_sub(left).saturating_sub(1);
    let label_style = border_label_base_style(block_style, gradient.is_some());
    let header_render = BorderLabelsRender {
        edge: FrameLabelEdge::Header,
        x: left + 1,
        y: top,
        width: line_width,
        labels: &props.header,
        block_style: label_style,
        active: ctx.active,
        hovered_label: ctx.hovered_label,
        fill_char: set.top,
        clip_rect: ctx.clip_rect,
        terminal_bg: ctx.terminal_bg,
    };
    let footer_render = BorderLabelsRender {
        edge: FrameLabelEdge::Footer,
        x: left + 1,
        y: bottom,
        width: line_width,
        labels: &props.footer,
        block_style: label_style,
        active: ctx.active,
        hovered_label: ctx.hovered_label,
        fill_char: set.bottom,
        clip_rect: ctx.clip_rect,
        terminal_bg: ctx.terminal_bg,
    };
    // Tabs claim exactly one border line; the other one renders plain labels.
    let (tabs_render, plain_render) = match props.tab_edge {
        TabEdge::Top => (&header_render, &footer_render),
        TabEdge::Bottom => (&footer_render, &header_render),
    };
    if !render_border_tabs(buf, props, tabs_render) {
        render_border_labels(buf, tabs_render);
    }
    render_border_labels(buf, plain_render);

    if let Some(inner_style) = props.inner_style() {
        fill_rect_clipped_style(
            f,
            geometry.body_rect,
            inner_style,
            ctx.clip_rect,
            ctx.terminal_bg,
        );
    }
}

fn render_plain_frame(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    rect: Rect,
    ctx: &FrameRenderCtx,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    let (block_style, _) = resolve_block_style(props, ctx.active, ctx.is_hovered);
    fill_rect_clipped_style(f, rect, block_style, ctx.clip_rect, ctx.terminal_bg);

    if let Some(inner_style) = props.inner_style() {
        fill_rect_clipped_style(f, rect, inner_style, ctx.clip_rect, ctx.terminal_bg);
    }
}

fn render_plain_frame_footer(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    geometry: &FrameGeometry,
    ctx: &FrameRenderCtx,
) {
    let Some(footer_rect) = geometry.footer_rect else {
        return;
    };

    let (block_style, _) = resolve_block_style(props, ctx.active, ctx.is_hovered);
    render_border_labels(
        f.buffer_mut(),
        &BorderLabelsRender {
            edge: FrameLabelEdge::Footer,
            x: footer_rect.x as i32,
            y: footer_rect.y as i32,
            width: footer_rect.w as i32,
            labels: &props.footer,
            block_style,
            active: ctx.active,
            hovered_label: ctx.hovered_label,
            fill_char: " ",
            clip_rect: ctx.clip_rect,
            terminal_bg: ctx.terminal_bg,
        },
    );
}

fn render_compact_frame(
    f: &mut crate::render::Frame<'_>,
    props: &FrameProps,
    rect: Rect,
    ctx: &FrameRenderCtx,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    let compact_rect = Rect { h: 1, ..rect };
    let (block_style, border_style) = resolve_block_style(props, ctx.active, ctx.is_hovered);
    let dash = border_horizontal_char(border_style);
    let block_rstyle = to_cell_style(block_style);
    let cap_left = usize::from(rect.w > 0);
    let cap_right = usize::from(rect.w > 1);
    let gradient = prepare_border_gradient(props, rect.w as usize);
    let line = match &gradient {
        Some(colors) => Line::from(
            colors
                .iter()
                .map(|&color| Span::styled(dash, block_rstyle.fg(to_cell_color(color))))
                .collect::<Vec<_>>(),
        ),
        None => Line::from(Span::styled(dash.repeat(rect.w as usize), block_rstyle)),
    };

    if style_uses_backdrop_bg(block_style) {
        clear_fg_preserve_bg_clipped(f, compact_rect, ctx.clip_rect);
    } else if style_paints_bg(block_style) {
        fill_rect_clipped_style(f, compact_rect, block_style, ctx.clip_rect, ctx.terminal_bg);
    }

    let buf = f.buffer_mut();
    render_line_clipped(
        buf,
        rect.x as i32,
        rect.y as i32,
        rect.w as i32,
        &line,
        ctx.clip_rect,
    );
    let block_style = border_label_base_style(block_style, gradient.is_some());
    let label_x = rect.x as i32 + cap_left as i32;
    let label_width = rect.w as i32 - cap_left as i32 - cap_right as i32;
    let header_render = BorderLabelsRender {
        edge: FrameLabelEdge::Header,
        x: label_x,
        y: rect.y as i32,
        width: label_width,
        labels: &props.header,
        block_style,
        active: ctx.active,
        hovered_label: ctx.hovered_label,
        fill_char: dash,
        clip_rect: ctx.clip_rect,
        terminal_bg: ctx.terminal_bg,
    };
    // A compact frame has one line, so tabs land there whatever `tab_edge` says.
    let rendered_tabs = render_border_tabs(buf, props, &header_render);
    if !rendered_tabs && props.header.has_labels() {
        render_border_labels(buf, &header_render);
    } else if !rendered_tabs {
        render_border_labels(
            buf,
            &BorderLabelsRender {
                edge: FrameLabelEdge::Footer,
                x: label_x,
                y: rect.y as i32,
                width: label_width,
                labels: &props.footer,
                block_style,
                active: ctx.active,
                hovered_label: ctx.hovered_label,
                fill_char: dash,
                clip_rect: ctx.clip_rect,
                terminal_bg: ctx.terminal_bg,
            },
        );
    }

    if (rendered_tabs || props.header.has_labels())
        && props.header.right.is_none()
        && props.footer.has_labels()
    {
        let mut footer_right = props.footer.clone();
        footer_right.left = None;
        footer_right.center = None;
        render_border_labels(
            buf,
            &BorderLabelsRender {
                edge: FrameLabelEdge::Footer,
                x: label_x,
                y: rect.y as i32,
                width: label_width,
                labels: &footer_right,
                block_style,
                active: ctx.active,
                hovered_label: ctx.hovered_label,
                fill_char: dash,
                clip_rect: ctx.clip_rect,
                terminal_bg: ctx.terminal_bg,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_borders_keep_the_gradient_and_solid_titles() {
        use crate::render::style::Color as CellColor;

        for (height, compact, collapsible) in
            [(4, true, false), (1, false, false), (2, false, true)]
        {
            let backend = crate::backend::terminal::TestBackend::new(12, height);
            let mut terminal = crate::backend::terminal::Terminal::new(backend).unwrap();
            let props = FrameProps {
                border: true,
                compact,
                collapsible,
                border_merge_mode: BorderMergeMode::Replace,
                border_gradient: Some(crate::ColorGradient::new(
                    Color::Rgb(20, 40, 60),
                    Color::Rgb(220, 100, 80),
                )),
                header: Box::new(BorderLabels {
                    left: Some(FrameLabel::new("Label")),
                    ..BorderLabels::default()
                }),
                tab_titles: vec!["Tab".into()],
                active_tab_style: Style::new().fg(Color::Green),
                ..FrameProps::default()
            };
            let geometry = crate::widgets::internal::compute_frame_geometry(
                &props,
                Rect {
                    x: 0,
                    y: 0,
                    w: 12,
                    h: height,
                },
                Default::default(),
                false,
            );
            terminal
                .draw(|frame| {
                    render_border_frame(
                        frame,
                        &props,
                        &geometry,
                        &FrameRenderCtx {
                            active: false,
                            is_hovered: false,
                            hovered_label: None,
                            clip_rect: None,
                            terminal_bg: None,
                        },
                    );
                    let buf = frame.buffer_mut();
                    let label = buf
                        .as_slice()
                        .iter()
                        .find(|cell| cell.symbol() == "L")
                        .unwrap();
                    let tab = buf
                        .as_slice()
                        .iter()
                        .find(|cell| cell.symbol() == "T")
                        .unwrap();
                    assert_eq!(
                        buf[(0, 0)].fg,
                        CellColor::Rgb(20, 40, 60),
                        "height {height}"
                    );
                    assert_eq!(
                        buf[(11, 0)].fg,
                        CellColor::Rgb(220, 100, 80),
                        "height {height}"
                    );
                    assert_eq!(label.fg, CellColor::Reset, "height {height}");
                    assert_eq!(tab.fg, CellColor::Green, "height {height}");
                })
                .unwrap();
        }
    }

    #[test]
    fn clipped_gradient_stays_anchored_to_the_full_frame() {
        let backend = crate::backend::terminal::TestBackend::new(5, 3);
        let mut terminal = crate::backend::terminal::Terminal::new(backend).unwrap();
        let props = FrameProps {
            border: true,
            border_merge_mode: BorderMergeMode::Replace,
            border_gradient: Some(crate::ColorGradient::new(
                Color::Rgb(0, 0, 0),
                Color::Rgb(200, 80, 40),
            )),
            ..FrameProps::default()
        };
        let geometry = crate::widgets::internal::compute_frame_geometry(
            &props,
            Rect {
                x: 0,
                y: 0,
                w: 5,
                h: 3,
            },
            Default::default(),
            false,
        );
        terminal
            .draw(|frame| {
                render_border_frame(
                    frame,
                    &props,
                    &geometry,
                    &FrameRenderCtx {
                        active: false,
                        is_hovered: false,
                        hovered_label: None,
                        clip_rect: Some(Rect {
                            x: 2,
                            y: 0,
                            w: 3,
                            h: 3,
                        }),
                        terminal_bg: None,
                    },
                );
                assert_eq!(
                    frame.buffer_mut()[(2, 0)].fg,
                    crate::render::style::Color::Rgb(100, 40, 20)
                );
            })
            .unwrap();
    }
}
