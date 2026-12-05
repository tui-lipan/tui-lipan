use crate::backend::ratatui_backend::common::{
    ClipBounds, DrawCellStyledCtx, draw_cell_styled, style_has_alpha_paint,
    to_ratatui_style_with_terminal_bg, truncate_spans, truncate_spans_start,
};
use crate::style::{Color, Rect, Span as LipanSpan, Style};
use crate::utils::spans::{self, display_width};
use crate::widgets::Overflow;
use ratatui::buffer::Buffer;
use ratatui::layout::Alignment;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget};
use unicode_segmentation::UnicodeSegmentation;

pub(crate) struct TextRenderCtx {
    pub rect: Rect,
    pub rrect: ratatui::layout::Rect,
    pub clip_rect: Option<Rect>,
    pub terminal_bg: Option<Color>,
    pub fade: Option<TextFade>,
}

/// Which clipped edges of a text render should fade out.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextFade {
    /// Columns the fade ramp spans.
    pub width: u16,
    pub source: FadeSource,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum FadeSource {
    /// Fade the right edge of every line that truncates.
    Truncated,
    /// The spans are already a marquee window; fade exactly these edges.
    Window { left: f32, right: f32 },
}

#[derive(Clone, Copy)]
struct LipanLineRenderCtx<'a> {
    clip: &'a ClipBounds,
    buf_bounds: &'a ClipBounds,
    terminal_bg: Option<Color>,
    alignment: Option<Alignment>,
}

pub(crate) fn render_text(
    f: &mut ratatui::Frame<'_>,
    spans: &[crate::style::Span],
    style: crate::style::Style,
    overflow: Overflow,
    ctx: TextRenderCtx,
) {
    render_text_into(
        f.buffer_mut(),
        spans,
        style,
        overflow,
        ctx,
        text_needs_cell_aware_render(spans, style),
    );
}

fn render_text_into(
    buf: &mut Buffer,
    spans: &[LipanSpan],
    style: Style,
    overflow: Overflow,
    ctx: TextRenderCtx,
    cell_aware: bool,
) {
    let overflow = match overflow {
        Overflow::Auto => {
            if ctx.rect.h <= 1 {
                Overflow::Ellipsis
            } else {
                Overflow::Wrap
            }
        }
        other => other,
    };

    let r_clip = ctx
        .clip_rect
        .map(crate::backend::ratatui_backend::common::to_ratatui_rect);
    let effective_rrect = if let Some(clip) = r_clip {
        ctx.rrect.intersection(clip)
    } else {
        ctx.rrect
    };

    if effective_rrect.is_empty() {
        return;
    }

    if cell_aware {
        render_text_cell_aware(
            buf,
            spans,
            style,
            overflow,
            ctx.rect,
            effective_rrect,
            (ctx.terminal_bg, ctx.fade),
        );
        return;
    }

    match overflow {
        Overflow::Clip => {
            let lines = split_styled_lines(spans, style, ctx.terminal_bg);
            let dy = (effective_rrect.y as i32)
                .saturating_sub(ctx.rect.y as i32)
                .max(0) as u16;
            let dx = (effective_rrect.x as i32)
                .saturating_sub(ctx.rect.x as i32)
                .max(0) as u16;
            let output_lines: Vec<Line> = lines.into_iter().map(Line::from).collect();
            let p = Paragraph::new(output_lines).scroll((dy, dx));
            p.render(effective_rrect, buf);
        }
        Overflow::ClipStart => {
            let lines = split_styled_lines(spans, style, ctx.terminal_bg);
            let visible_start = (effective_rrect.y as i32)
                .saturating_sub(ctx.rect.y as i32)
                .max(0) as usize;
            let max_lines = effective_rrect.height as usize;
            let output_lines: Vec<Line> = lines
                .into_iter()
                .skip(visible_start)
                .take(max_lines)
                .map(|line| {
                    let clipped = truncate_spans_start(line, ctx.rect.w);
                    Line::from(clipped).alignment(Alignment::Right)
                })
                .collect();

            let p = Paragraph::new(output_lines);
            p.render(effective_rrect, buf);
        }
        Overflow::Wrap => {
            let wrapped = wrap_text_spans(spans, style, ctx.rect.w, ctx.terminal_bg);
            let dy = (effective_rrect.y as i32)
                .saturating_sub(ctx.rect.y as i32)
                .max(0) as u16;
            let dx = (effective_rrect.x as i32)
                .saturating_sub(ctx.rect.x as i32)
                .max(0) as u16;

            if dx == 0 && effective_rrect.width == ctx.rect.w {
                let p = Paragraph::new(wrapped).scroll((dy, 0));
                p.render(effective_rrect, buf);
            } else {
                render_wrapped_text_via_temp_buffer(
                    buf,
                    wrapped,
                    ctx.rect.w,
                    effective_rrect,
                    dy,
                    dx,
                );
            }
        }
        Overflow::Ellipsis => {
            let lines = split_styled_lines(spans, style, ctx.terminal_bg);

            // Truncate and render
            let visible_start = (effective_rrect.y as i32)
                .saturating_sub(ctx.rect.y as i32)
                .max(0) as usize;
            let max_lines = effective_rrect.height as usize;
            let total_lines = lines.len();
            let mut output_lines = Vec::new();
            let mut truncated_lines = Vec::new();

            for (i, line) in lines
                .into_iter()
                .skip(visible_start)
                .enumerate()
                .take(max_lines)
            {
                let line_width: usize = line
                    .iter()
                    .map(|span| spans::display_width(span.content.as_ref()))
                    .sum();
                let mut truncated = if ctx.fade.is_some() && line_width > ctx.rect.w as usize {
                    line
                } else {
                    truncate_spans(line, ctx.rect.w)
                };

                if i == max_lines - 1 && total_lines > max_lines {
                    let has_ellipsis = truncated
                        .last()
                        .map(|s| s.content.as_ref().ends_with('…'))
                        .unwrap_or(false);

                    if !has_ellipsis {
                        let ell = "…";
                        truncated.push(ratatui::text::Span::raw(ell));
                        truncated = truncate_spans(truncated, ctx.rect.w);
                    }
                }

                truncated_lines.push(line_width > ctx.rect.w as usize);
                output_lines.push(Line::from(truncated));
            }

            // Apply the horizontal clip offset so a rect clipped on the left
            // (e.g. scrolled horizontally) shows the visible portion rather than
            // the start of the text. Mirrors the `Clip`/`Wrap` paths and the
            // vertical `visible_start` handling above.
            let dx = (effective_rrect.x as i32)
                .saturating_sub(ctx.rect.x as i32)
                .max(0) as u16;
            let p = Paragraph::new(output_lines).scroll((0, dx));
            p.render(effective_rrect, buf);
            if let Some(fade) = ctx.fade {
                apply_text_fade(
                    buf,
                    &truncated_lines,
                    effective_rrect,
                    fade,
                    ctx.terminal_bg,
                );
            }
        }
        Overflow::Auto => unreachable!("Auto is resolved above"),
    }
}

/// Paint the text's opaque coverage into a scratch buffer with the same layout as the real text.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn clear_opaque_text_background(
    mask: &mut crate::backend::ratatui_backend::SolidBackgroundMask,
    spans: &[LipanSpan],
    style: Style,
    overflow: Overflow,
    ctx: TextRenderCtx,
) {
    use crate::backend::ratatui_backend::common::paint_replaces_background;
    use ratatui::style::Color as RColor;

    let coverage_spans: Vec<_> = spans
        .iter()
        .map(|span| {
            let paint = style.patch(span.style).resolve_color_transforms().bg;
            let coverage = paint.filter(|&bg| paint_replaces_background(bg)).map(|bg| {
                // Keep Reset so the clipped Wrap path can restore the underlay as usual.
                if bg.color() == Color::Reset {
                    Color::Reset
                } else {
                    Color::White
                }
            });
            LipanSpan {
                style: Style {
                    bg: coverage.map(Into::into),
                    ..Style::default()
                },
                ..span.clone()
            }
        })
        .collect();
    if coverage_spans.iter().all(|span| span.style.bg.is_none()) {
        return;
    }

    let mut buffer = Buffer::empty(ctx.rrect);
    for cell in &mut buffer.content {
        cell.bg = RColor::Blue;
    }
    render_text_into(
        &mut buffer,
        &coverage_spans,
        Style::default(),
        overflow,
        ctx,
        text_needs_cell_aware_render(spans, style),
    );
    for y in buffer.area.top()..buffer.area.bottom() {
        for x in buffer.area.left()..buffer.area.right() {
            if buffer[(x, y)].bg != RColor::Blue {
                mask.clear_rect(ratatui::layout::Rect::new(x, y, 1, 1));
            }
        }
    }
}

// ── Cell-aware alpha paint path ──────────────────────────────────────

fn text_needs_cell_aware_render(spans: &[LipanSpan], base_style: Style) -> bool {
    if spans.is_empty() {
        return style_has_alpha_paint(base_style);
    }

    spans
        .iter()
        .any(|span| style_has_alpha_paint(base_style.patch(span.style)))
}

fn render_text_cell_aware(
    buf: &mut Buffer,
    spans: &[LipanSpan],
    style: Style,
    overflow: Overflow,
    rect: Rect,
    effective_rrect: ratatui::layout::Rect,
    paint: (Option<Color>, Option<TextFade>),
) {
    let (terminal_bg, fade) = paint;
    let clip_rect = rect_from_ratatui(effective_rrect);
    let clip = ClipBounds::from_rect(clip_rect);
    let buf_bounds = ClipBounds::from_rrect(buf.area);
    let line_ctx = |alignment: Option<Alignment>| LipanLineRenderCtx {
        clip: &clip,
        buf_bounds: &buf_bounds,
        terminal_bg,
        alignment,
    };

    match overflow {
        Overflow::Clip => {
            let lines = split_styled_lipan_lines(spans, style);
            render_lipan_lines(buf, &lines, rect, line_ctx(None));
        }
        Overflow::ClipStart => {
            let visible_start = (effective_rrect.y as i32)
                .saturating_sub(rect.y as i32)
                .max(0) as usize;
            let max_lines = effective_rrect.height as usize;
            let lines: Vec<Vec<LipanSpan>> = split_styled_lipan_lines(spans, style)
                .into_iter()
                .skip(visible_start)
                .take(max_lines)
                .map(|line| truncate_lipan_spans_start(line, rect.w))
                .collect();

            render_lipan_lines_at(
                buf,
                &lines,
                effective_rrect.x as i32,
                effective_rrect.y as i32,
                effective_rrect.width as i32,
                line_ctx(Some(Alignment::Right)),
            );
        }
        Overflow::Wrap => {
            let lines = wrap_text_spans_lipan(spans, style, rect.w);
            render_lipan_lines(buf, &lines, rect, line_ctx(None));
        }
        Overflow::Ellipsis => {
            let lines = split_styled_lipan_lines(spans, style);
            let visible_start = (effective_rrect.y as i32)
                .saturating_sub(rect.y as i32)
                .max(0) as usize;
            let max_lines = effective_rrect.height as usize;
            let total_lines = lines.len();
            let mut output_lines: Vec<Vec<LipanSpan>> = Vec::new();
            let mut truncated_lines = Vec::new();
            for (i, line) in lines
                .into_iter()
                .skip(visible_start)
                .enumerate()
                .take(max_lines)
            {
                let was_truncated = spans::spans_width(&line) > rect.w as usize;
                let mut truncated = if fade.is_some() && was_truncated {
                    spans::take_prefix_spans(&line, rect.w as usize).0
                } else {
                    truncate_lipan_spans(line, rect.w)
                };
                if i == max_lines.saturating_sub(1) && total_lines > max_lines {
                    let has_ellipsis = truncated
                        .last()
                        .map(|s| s.content.as_ref().ends_with('…'))
                        .unwrap_or(false);

                    if !has_ellipsis {
                        truncated.push(LipanSpan::new("…"));
                        truncated = truncate_lipan_spans(truncated, rect.w);
                    }
                }
                truncated_lines.push(was_truncated);
                output_lines.push(truncated);
            }

            // Draw from the element's true left (`rect.x`, which may be left of
            // the clip when horizontally scrolled) so per-cell clipping shows the
            // visible portion rather than the start. Vertical position uses the
            // already-skipped `effective_rrect.y`. No-op when unclipped.
            render_lipan_lines_at(
                buf,
                &output_lines,
                rect.x as i32,
                effective_rrect.y as i32,
                rect.w as i32,
                line_ctx(None),
            );
            if let Some(fade) = fade {
                apply_text_fade(buf, &truncated_lines, effective_rrect, fade, terminal_bg);
            }
        }
        Overflow::Auto => unreachable!("Auto is resolved above"),
    }
}

fn apply_text_fade(
    buf: &mut Buffer,
    truncated_lines: &[bool],
    visible: ratatui::layout::Rect,
    fade: TextFade,
    fallback_bg: Option<Color>,
) {
    match fade.source {
        FadeSource::Truncated => {
            for (i, truncated) in truncated_lines.iter().enumerate() {
                if !truncated {
                    continue;
                }
                let y = visible.y.saturating_add(i as u16);
                if y >= visible.bottom() {
                    break;
                }
                crate::backend::ratatui_backend::common::fade_edge_cells(
                    buf,
                    y,
                    visible.x,
                    visible.right(),
                    fade.width,
                    (0.0, 1.0),
                    fallback_bg,
                );
            }
        }
        FadeSource::Window { left, right } => {
            crate::backend::ratatui_backend::common::fade_edge_cells(
                buf,
                visible.y,
                visible.x,
                visible.right(),
                fade.width,
                (left, right),
                fallback_bg,
            );
        }
    }
}

fn rect_from_ratatui(rect: ratatui::layout::Rect) -> Rect {
    Rect {
        x: rect.x.min(i16::MAX as u16) as i16,
        y: rect.y.min(i16::MAX as u16) as i16,
        w: rect.width,
        h: rect.height,
    }
}

fn render_lipan_lines(
    buf: &mut Buffer,
    lines: &[Vec<LipanSpan>],
    rect: Rect,
    ctx: LipanLineRenderCtx<'_>,
) {
    render_lipan_lines_at(buf, lines, rect.x as i32, rect.y as i32, rect.w as i32, ctx);
}

fn render_lipan_lines_at(
    buf: &mut Buffer,
    lines: &[Vec<LipanSpan>],
    start_x: i32,
    start_y: i32,
    max_width: i32,
    ctx: LipanLineRenderCtx<'_>,
) {
    for (idx, line) in lines.iter().enumerate() {
        let y = start_y.saturating_add(idx as i32);
        render_lipan_line_clipped(buf, start_x, y, max_width, line, ctx);
    }
}

fn render_lipan_line_clipped(
    buf: &mut Buffer,
    start_x: i32,
    y: i32,
    max_width: i32,
    line: &[LipanSpan],
    ctx: LipanLineRenderCtx<'_>,
) {
    let LipanLineRenderCtx {
        clip,
        buf_bounds,
        terminal_bg,
        alignment,
    } = ctx;
    if max_width <= 0 {
        return;
    }

    if y < clip.min_y || y >= clip.max_y || y < buf_bounds.min_y || y >= buf_bounds.max_y {
        return;
    }

    let content_width = lipan_line_width(line) as i32;
    let offset_x = match alignment {
        Some(Alignment::Center) => max_width.saturating_sub(content_width) / 2,
        Some(Alignment::Right) => max_width.saturating_sub(content_width),
        _ => 0,
    };

    let mut x = start_x.saturating_add(offset_x);
    let end_x = start_x.saturating_add(max_width);

    for span in line {
        for grapheme in span.content.as_ref().graphemes(true) {
            if x >= end_x || x >= clip.max_x {
                break;
            }

            if grapheme == "\t" {
                let w = 4;
                if x + w > end_x {
                    break;
                }
                for _ in 0..w {
                    if x >= clip.max_x {
                        break;
                    }
                    draw_cell_styled(
                        buf,
                        x,
                        y,
                        " ",
                        span.style,
                        DrawCellStyledCtx {
                            clip,
                            buf_bounds,
                            terminal_bg,
                        },
                    );
                    x += 1;
                }
                continue;
            }

            if grapheme.chars().any(char::is_control) {
                continue;
            }
            let width = display_width(grapheme) as i32;
            if width == 0 {
                continue;
            }
            if x + width > end_x || x + width > clip.max_x {
                break;
            }

            let first_cell_visible = clip.contains(x, y) && buf_bounds.contains(x, y);
            draw_cell_styled(
                buf,
                x,
                y,
                grapheme,
                span.style,
                DrawCellStyledCtx {
                    clip,
                    buf_bounds,
                    terminal_bg,
                },
            );
            if first_cell_visible && width > 1 {
                reset_wide_continuation_cells(buf, x, y, width, clip, buf_bounds);
            }
            x += width;
        }
    }
}

fn reset_wide_continuation_cells(
    buf: &mut Buffer,
    start_x: i32,
    y: i32,
    width: i32,
    clip: &ClipBounds,
    buf_bounds: &ClipBounds,
) {
    for x in (start_x + 1)..(start_x + width) {
        if !clip.contains(x, y) || !buf_bounds.contains(x, y) {
            continue;
        }
        if let Some(cell) = buf.cell_mut((x as u16, y as u16)) {
            cell.reset();
        }
    }
}

fn lipan_line_width(line: &[LipanSpan]) -> usize {
    line.iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn split_styled_lipan_lines(spans: &[LipanSpan], base_style: Style) -> Vec<Vec<LipanSpan>> {
    spans::split_spans_on_newlines(spans)
        .into_iter()
        .map(|line| {
            line.into_iter()
                .map(|mut span| {
                    span.style = base_style.patch(span.style);
                    span
                })
                .collect()
        })
        .collect()
}

fn wrap_text_spans_lipan(
    spans: &[LipanSpan],
    base_style: Style,
    wrap_width: u16,
) -> Vec<Vec<LipanSpan>> {
    let logical_lines = split_styled_lipan_lines(spans, base_style);

    if wrap_width == 0 {
        return vec![Vec::new(); logical_lines.len().max(1)];
    }

    let mut result = Vec::new();

    for logical_line in logical_lines {
        let visual_lines =
            crate::utils::text::wrap_spans_for_budgets(&logical_line, wrap_width, wrap_width);
        result.extend(visual_lines);
    }

    if result.is_empty() {
        result.push(Vec::new());
    }

    result
}

fn truncate_lipan_spans(spans: Vec<LipanSpan>, max_width: u16) -> Vec<LipanSpan> {
    spans::truncate_spans(&spans, max_width as usize)
}

fn truncate_lipan_spans_start(spans: Vec<LipanSpan>, max_width: u16) -> Vec<LipanSpan> {
    spans::truncate_spans_start(&spans, max_width as usize)
}

// ── Word-aware wrapping (delegates to shared wrap_spans_for_budgets) ─

/// Wrap text spans using the shared `wrap_spans_for_budgets` utility,
/// ensuring measurement and rendering always agree on line count.
fn wrap_text_spans(
    spans: &[crate::style::Span],
    base_style: crate::style::Style,
    wrap_width: u16,
    terminal_bg: Option<Color>,
) -> Vec<Line<'static>> {
    use crate::widgets::internal::split_spans_on_newlines;

    let logical_lines = split_spans_on_newlines(spans);

    if wrap_width == 0 {
        return vec![Line::default(); logical_lines.len().max(1)];
    }

    let mut result = Vec::new();

    for logical_line in logical_lines {
        let visual_lines =
            crate::utils::text::wrap_spans_for_budgets(&logical_line, wrap_width, wrap_width);
        for vline in visual_lines {
            let rat_spans: Vec<ratatui::text::Span<'static>> = vline
                .into_iter()
                .map(|s| {
                    let content = crate::utils::text::strip_controls(s.content.as_ref());
                    ratatui::text::Span::styled(
                        content.into_owned(),
                        to_ratatui_style_with_terminal_bg(base_style.patch(s.style), terminal_bg),
                    )
                })
                .collect();
            result.push(Line::from(rat_spans));
        }
    }

    if result.is_empty() {
        result.push(Line::default());
    }

    result
}

// ── Temp-buffer path (clipped wrap) ──────────────────────────────────

fn render_wrapped_text_via_temp_buffer(
    main_buf: &mut Buffer,
    wrapped_lines: Vec<Line<'static>>,
    width: u16,
    effective_rrect: ratatui::layout::Rect,
    dy: u16,
    dx: u16,
) {
    let temp_h = effective_rrect.height;
    if width == 0 || temp_h == 0 {
        return;
    }

    let temp_area = ratatui::layout::Rect::new(0, 0, width, temp_h);
    let mut temp_buf = Buffer::empty(temp_area);
    // Paragraph leaves cells outside its graphemes untouched. Mark those cells so copying the
    // clipped result preserves the same transparency instead of replacing the underlay with the
    // temporary buffer's blank initialization. Plain text strips control characters before this
    // path, so NUL cannot collide with a rendered glyph.
    const UNTOUCHED: &str = "\0";
    for cell in &mut temp_buf.content {
        cell.set_symbol(UNTOUCHED);
    }

    Paragraph::new(wrapped_lines)
        .scroll((dy, dx))
        .render(temp_area, &mut temp_buf);

    for y in 0..effective_rrect.height {
        for x in 0..effective_rrect.width {
            if let Some(cell) = temp_buf.cell((x, y))
                && cell.symbol() != UNTOUCHED
                && let Some(dst_cell) =
                    main_buf.cell_mut((effective_rrect.x + x, effective_rrect.y + y))
            {
                let saved_bg = dst_cell.bg;
                *dst_cell = cell.clone();
                if dst_cell.bg == ratatui::style::Color::Reset {
                    dst_cell.bg = saved_bg;
                }
            }
        }
    }
}

// ── Shared helpers ───────────────────────────────────────────────────

fn split_styled_lines<'a>(
    spans: &'a [crate::style::Span],
    style: crate::style::Style,
    terminal_bg: Option<Color>,
) -> Vec<Vec<ratatui::text::Span<'a>>> {
    let mut lines = Vec::new();
    let mut current_line = Vec::new();

    for span in spans {
        let s_content = span.content.as_ref();
        for (i, part) in s_content.split('\n').enumerate() {
            if i > 0 {
                lines.push(current_line);
                current_line = Vec::new();
            }
            if !part.is_empty() {
                let cell_style = style.patch(span.style);
                let mut segment_start = 0usize;
                for (byte, ch) in part.char_indices() {
                    if !ch.is_control() {
                        continue;
                    }
                    if segment_start < byte {
                        current_line.push(ratatui::text::Span::styled(
                            &part[segment_start..byte],
                            to_ratatui_style_with_terminal_bg(cell_style, terminal_bg),
                        ));
                    }
                    segment_start = byte + ch.len_utf8();
                }
                if segment_start < part.len() {
                    current_line.push(ratatui::text::Span::styled(
                        &part[segment_start..],
                        to_ratatui_style_with_terminal_bg(cell_style, terminal_bg),
                    ));
                }
            }
        }
    }
    lines.push(current_line);
    lines
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color as RColor;

    use super::{TextRenderCtx, render_text, split_styled_lines};
    use crate::backend::ratatui_backend::common::{blend_paint_over_ratatui, to_ratatui_rect};
    use crate::style::{Color, Paint, Rect, Span, Style};
    use crate::widgets::Overflow;

    #[test]
    fn split_styled_lines_preserves_newline_boundaries() {
        let spans = [Span::from("first\nsecond"), Span::from("\nthird")];
        let lines = split_styled_lines(&spans, Style::default(), None);

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), 1);
        assert_eq!(lines[0][0].content.as_ref(), "first");
        assert_eq!(lines[1].len(), 1);
        assert_eq!(lines[1][0].content.as_ref(), "second");
        assert_eq!(lines[2].len(), 1);
        assert_eq!(lines[2][0].content.as_ref(), "third");
    }

    #[test]
    fn split_styled_lines_keeps_empty_middle_lines() {
        let spans = [Span::from("a\n\nb")];
        let lines = split_styled_lines(&spans, Style::default(), None);

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0][0].content.as_ref(), "a");
        assert!(lines[1].is_empty());
        assert_eq!(lines[2][0].content.as_ref(), "b");
    }

    #[test]
    fn plain_text_paint_skips_control_characters() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 3,
            h: 1,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::new(backend).expect("terminal should init");

        terminal
            .draw(|f| {
                render_text(
                    f,
                    &[Span::from("a\0\u{7}b")],
                    Style::default(),
                    Overflow::Clip,
                    TextRenderCtx {
                        rect,
                        rrect: to_ratatui_rect(rect),
                        clip_rect: None,
                        terminal_bg: None,
                        fade: None,
                    },
                );
            })
            .expect("draw should succeed");

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "a");
        assert_eq!(buffer[(1, 0)].symbol(), "b");
        assert_eq!(buffer[(2, 0)].symbol(), " ");
    }

    #[test]
    fn clipped_wrapped_text_only_overwrites_cells_it_paints() {
        let full = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 2,
        };
        let visible = Rect { w: 5, ..full };
        let render = |content: &str| {
            let backend = TestBackend::new(visible.w, visible.h);
            let mut terminal = Terminal::new(backend).expect("terminal should init");
            terminal
                .draw(|f| {
                    for cell in &mut f.buffer_mut().content {
                        cell.set_symbol("─");
                    }
                    render_text(
                        f,
                        &[Span::from(content.to_owned())],
                        Style::default(),
                        Overflow::Wrap,
                        TextRenderCtx {
                            rect: full,
                            rrect: to_ratatui_rect(visible),
                            clip_rect: Some(visible),
                            terminal_bg: None,
                            fade: None,
                        },
                    );
                })
                .expect("draw should succeed");
            std::array::from_fn(|y| {
                (0..visible.w)
                    .map(|x| terminal.backend().buffer()[(x, y as u16)].symbol())
                    .collect::<String>()
            })
        };

        assert_eq!(render("x"), ["x────", "─────"]);
        assert_eq!(render(""), ["─────", "─────"]);
    }

    #[test]
    fn alpha_foreground_uses_existing_cell_background() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 6,
            h: 1,
        };
        let panel_bg = RColor::Rgb(0x15, 0x15, 0x19);
        let terminal_bg = Color::Rgb(0x23, 0x23, 0x29);
        let alpha_fg = Paint::rgba(0xff, 0xff, 0xff, 0x40);
        let spans = [Span::from("alpha")];
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::new(backend).expect("terminal should init");

        terminal
            .draw(|f| {
                for cell in &mut f.buffer_mut().content {
                    cell.bg = panel_bg;
                }
                render_text(
                    f,
                    &spans,
                    Style::new().fg(alpha_fg),
                    Overflow::Clip,
                    TextRenderCtx {
                        rect,
                        rrect: to_ratatui_rect(rect),
                        clip_rect: None,
                        terminal_bg: Some(terminal_bg),
                        fade: None,
                    },
                );
            })
            .expect("draw should succeed");

        let cell = &terminal.backend().buffer()[(0, 0)];
        let expected = blend_paint_over_ratatui(alpha_fg, panel_bg);
        let fallback = blend_paint_over_ratatui(alpha_fg, RColor::Rgb(0x23, 0x23, 0x29));

        assert_eq!(cell.symbol(), "a");
        assert_eq!(cell.bg, panel_bg);
        assert_eq!(Some(cell.fg), expected);
        assert_ne!(Some(cell.fg), fallback);
    }

    #[test]
    fn alpha_text_clears_wide_grapheme_continuation_cell() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 1,
        };
        let panel_bg = RColor::Rgb(0x15, 0x15, 0x19);
        let alpha_fg = Paint::rgba(0xff, 0xff, 0xff, 0x40);
        let spans = [Span::from("你a")];
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::new(backend).expect("terminal should init");

        terminal
            .draw(|f| {
                for cell in &mut f.buffer_mut().content {
                    cell.set_symbol("x");
                    cell.bg = panel_bg;
                }
                render_text(
                    f,
                    &spans,
                    Style::new().fg(alpha_fg),
                    Overflow::Clip,
                    TextRenderCtx {
                        rect,
                        rrect: to_ratatui_rect(rect),
                        clip_rect: None,
                        terminal_bg: Some(Color::Rgb(0x23, 0x23, 0x29)),
                        fade: None,
                    },
                );
            })
            .expect("draw should succeed");

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "你");
        assert_eq!(buffer[(1, 0)].symbol(), " ");
        assert_eq!(buffer[(2, 0)].symbol(), "a");
    }
}
