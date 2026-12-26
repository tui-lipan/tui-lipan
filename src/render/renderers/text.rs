use crate::render::buffer::Buffer;
use crate::render::common::{
    ClipBounds, DrawCellStyledCtx, draw_cell_styled, style_has_alpha_paint,
    to_cell_style_with_terminal_bg, truncate_spans, truncate_spans_start,
};
use crate::render::layout::Alignment;
use crate::render::primitives::{Paragraph, Widget};
use crate::render::text::Line;
use crate::style::{Color, Rect, Span as LipanSpan, Style};
use crate::utils::spans::{self, display_width};
use crate::widgets::Overflow;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) struct TextRenderCtx {
    pub rect: Rect,
    pub rrect: crate::render::layout::Rect,
    pub clip_rect: Option<Rect>,
    pub terminal_bg: Option<Color>,
}

#[derive(Clone, Copy)]
struct LipanLineRenderCtx<'a> {
    clip: &'a ClipBounds,
    buf_bounds: &'a ClipBounds,
    terminal_bg: Option<Color>,
    alignment: Option<Alignment>,
}

/// Whether one line of `text` fits in `columns` even if every character takes
/// its widest form. Measuring clusters costs more than reusing them saves, so
/// a nearly full line of joined emoji can fit and still get `false`.
fn surely_fits(text: &str, columns: u16) -> bool {
    let mut left = columns;
    for ch in text.chars() {
        let widest = match ch {
            '\u{300}'..='\u{36f}' => 0,
            _ if ch.is_control() => return false,
            ..'\u{800}' => 1,
            '\u{17d8}' => 3,
            _ => 2,
        };
        let Some(rest) = left.checked_sub(widest) else {
            return false;
        };
        left = rest;
    }
    true
}

pub(crate) fn render_text(
    f: &mut crate::render::Frame<'_>,
    spans: &[crate::style::Span],
    style: crate::style::Style,
    overflow: Overflow,
    ctx: TextRenderCtx,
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

    let r_clip = ctx.clip_rect.map(crate::render::common::to_buffer_rect);
    let effective_rrect = if let Some(clip) = r_clip {
        ctx.rrect.intersection(clip)
    } else {
        ctx.rrect
    };

    if effective_rrect.is_empty() {
        return;
    }

    let visible_start = (i32::from(effective_rrect.y) - i32::from(ctx.rect.y)).max(0) as usize;
    let max_lines = usize::from(effective_rrect.height);
    // An ellipsis needs one more logical line to detect hidden content.
    let limit = visible_start + max_lines + usize::from(overflow == Overflow::Ellipsis);

    // A single span uses the same resolved style for the alpha check and
    // the direct write. Patching twice also resolves color transforms twice.
    let single = match spans {
        [span] => {
            // Even an empty overlay consumes pending base transforms.
            let ink = if style.fg_transform.is_none()
                && style.bg_transform.is_none()
                && span.style.is_empty()
            {
                style
            } else {
                style.patch(span.style)
            };
            Some((span, ink))
        }
        _ => None,
    };
    let cell_aware = match single {
        Some((_, ink)) => style_has_alpha_paint(ink),
        None if spans.is_empty() => style_has_alpha_paint(style),
        None => spans
            .iter()
            .any(|span| style_has_alpha_paint(style.patch(span.style))),
    };
    if cell_aware {
        render_text_cell_aware(
            f.buffer_for_rows(effective_rrect),
            spans,
            style,
            overflow,
            &ctx,
            effective_rrect,
            limit,
        );
        return;
    }

    // A fitting, left-aligned label needs no line vectors, wrapping or
    // ellipsis work. Keep clipping and cell writes in the native buffer.
    if let Some((span, ink)) = single
        && (matches!(overflow, Overflow::Clip | Overflow::Ellipsis)
            || (overflow == Overflow::Wrap && effective_rrect.width == ctx.rect.w))
        && i32::from(effective_rrect.x) == i32::from(ctx.rect.x)
        && i32::from(effective_rrect.y) == i32::from(ctx.rect.y)
        && span.content.len() <= usize::from(ctx.rect.w)
        && spans::is_printable_ascii(&span.content)
    {
        let right = effective_rrect.right().min(f.area().right());
        let visible = usize::from(right.saturating_sub(effective_rrect.x)).min(span.content.len());
        f.write_ascii(
            effective_rrect.x,
            effective_rrect.y,
            &span.content[..visible],
            to_cell_style_with_terminal_bg(ink, ctx.terminal_bg),
        );
        return;
    }

    // A UTF-8 byte limit would reject fitting wide letters. Let the grid
    // validate complete glyphs and column count before consuming a fresh row.
    if let Some((span, ink)) = single
        && matches!(
            overflow,
            Overflow::Ellipsis | Overflow::Clip | Overflow::Wrap
        )
        && i32::from(effective_rrect.x) == i32::from(ctx.rect.x)
        && i32::from(effective_rrect.y) == i32::from(ctx.rect.y)
        && effective_rrect.width == ctx.rect.w
        && span.content.len() <= usize::from(ctx.rect.w) * 3 / 2
        && f.try_write_label(
            effective_rrect,
            &span.content,
            to_cell_style_with_terminal_bg(ink, ctx.terminal_bg),
        )
    {
        return;
    }

    // Emoji, accents and other clusters fail the check above. The grid can
    // still keep their measured glyphs across paints. It would clip labels
    // that do not fit, so leave those to the layout below.
    if let Some((span, ink)) = single
        && matches!(
            overflow,
            Overflow::Ellipsis | Overflow::Clip | Overflow::Wrap
        )
        && effective_rrect.x == f.area().x
        && i32::from(effective_rrect.x) == i32::from(ctx.rect.x)
        && i32::from(effective_rrect.y) == i32::from(ctx.rect.y)
        && effective_rrect.intersection(f.area()) == effective_rrect
        && effective_rrect.width == ctx.rect.w
        && surely_fits(&span.content, ctx.rect.w)
    {
        f.write_label_clipped(
            effective_rrect,
            &span.content,
            to_cell_style_with_terminal_bg(ink, ctx.terminal_bg),
        );
        return;
    }

    // A logical line maps directly to a screen row until the first wrap.
    // Validate the skipped rows too, before painting anything. Rows below
    // the clip cannot affect this frame.
    if let Some((span, ink)) = single
        && matches!(overflow, Overflow::Wrap | Overflow::Clip)
        && i32::from(effective_rrect.x) == i32::from(ctx.rect.x)
        && effective_rrect.width == ctx.rect.w
        && effective_rrect.intersection(f.area()) == effective_rrect
    {
        let rows = span.content.split('\n').take(limit);
        if rows
            .clone()
            .all(|row| row.len() <= usize::from(ctx.rect.w) && spans::is_printable_ascii(row))
        {
            let ink = to_cell_style_with_terminal_bg(ink, ctx.terminal_bg);
            for (y, row) in
                (effective_rrect.y..effective_rrect.bottom()).zip(rows.skip(visible_start))
            {
                if !row.is_empty() {
                    f.write_ascii(effective_rrect.x, y, row, ink);
                }
            }
            return;
        }
    }

    let buf = f.buffer_for_rows(effective_rrect);
    match overflow {
        Overflow::Clip => {
            let lines = split_styled_lines(spans, style, ctx.terminal_bg, limit);
            let dy = visible_start as u16;
            let dx = (effective_rrect.x as i32)
                .saturating_sub(ctx.rect.x as i32)
                .max(0) as u16;
            let output_lines: Vec<Line> = lines.into_iter().map(Line::from).collect();
            let p = Paragraph::new(output_lines).scroll((dy, dx));
            p.render(effective_rrect, buf);
        }
        Overflow::ClipStart => {
            let lines = split_styled_lines(spans, style, ctx.terminal_bg, limit);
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
            let wrapped = wrap_text_spans(spans, style, ctx.rect.w, ctx.terminal_bg, limit);
            let dy = visible_start as u16;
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
            let lines = split_styled_lines(spans, style, ctx.terminal_bg, limit);

            // Truncate and render
            let total_lines = lines.len();
            let mut output_lines = Vec::new();

            for (i, line) in lines
                .into_iter()
                .skip(visible_start)
                .enumerate()
                .take(max_lines)
            {
                let mut truncated = truncate_spans(line, ctx.rect.w);

                if i == max_lines - 1 && total_lines > max_lines {
                    let has_ellipsis = truncated
                        .last()
                        .map(|s| s.content.as_ref().ends_with('…'))
                        .unwrap_or(false);

                    if !has_ellipsis {
                        let ell = "…";
                        truncated.push(crate::render::text::Span::raw(ell));
                        truncated = truncate_spans(truncated, ctx.rect.w);
                    }
                }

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
        }
        Overflow::Auto => unreachable!("Auto is resolved above"),
    }
}

// ── Cell-aware alpha paint path ──────────────────────────────────────

fn render_text_cell_aware(
    buf: &mut Buffer,
    spans: &[LipanSpan],
    style: Style,
    overflow: Overflow,
    ctx: &TextRenderCtx,
    effective_rrect: crate::render::layout::Rect,
    limit: usize,
) {
    let rect = ctx.rect;
    let terminal_bg = ctx.terminal_bg;
    let clip_rect = rect_from_buffer(effective_rrect);
    let clip = ClipBounds::from_rect(clip_rect);
    let buf_bounds = ClipBounds::from_rrect(buf.area());
    let line_ctx = |alignment: Option<Alignment>| LipanLineRenderCtx {
        clip: &clip,
        buf_bounds: &buf_bounds,
        terminal_bg,
        alignment,
    };

    match overflow {
        Overflow::Clip => {
            let lines = split_styled_lipan_lines(spans, style, limit);
            render_lipan_lines(buf, &lines, rect, line_ctx(None));
        }
        Overflow::ClipStart => {
            let visible_start = (effective_rrect.y as i32)
                .saturating_sub(rect.y as i32)
                .max(0) as usize;
            let max_lines = effective_rrect.height as usize;
            let lines: Vec<Vec<LipanSpan>> = split_styled_lipan_lines(spans, style, limit)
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
            let lines = wrap_text_spans_lipan(spans, style, rect.w, limit);
            render_lipan_lines(buf, &lines, rect, line_ctx(None));
        }
        Overflow::Ellipsis => {
            let lines = split_styled_lipan_lines(spans, style, limit);
            let visible_start = (effective_rrect.y as i32)
                .saturating_sub(rect.y as i32)
                .max(0) as usize;
            let max_lines = effective_rrect.height as usize;
            let total_lines = lines.len();
            let output_lines: Vec<Vec<LipanSpan>> = lines
                .into_iter()
                .skip(visible_start)
                .enumerate()
                .take(max_lines)
                .map(|(i, line)| {
                    let mut truncated = truncate_lipan_spans(line, rect.w);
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
                    truncated
                })
                .collect();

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
        }
        Overflow::Auto => unreachable!("Auto is resolved above"),
    }
}

fn rect_from_buffer(rect: crate::render::layout::Rect) -> Rect {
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
            x += width;
        }
    }
}

fn lipan_line_width(line: &[LipanSpan]) -> usize {
    line.iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn split_styled_lipan_lines(
    spans: &[LipanSpan],
    base_style: Style,
    limit: usize,
) -> Vec<Vec<LipanSpan>> {
    spans::split_span_lines_up_to(spans, limit)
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
    limit: usize,
) -> Vec<Vec<LipanSpan>> {
    let logical_lines = split_styled_lipan_lines(spans, base_style, limit);

    if wrap_width == 0 {
        return vec![Vec::new(); logical_lines.len().max(1)];
    }

    let mut result = Vec::new();

    for logical_line in logical_lines {
        if result.len() >= limit {
            break;
        }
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
    limit: usize,
) -> Vec<Line<'static>> {
    let logical_lines = spans::split_span_lines_up_to(spans, limit);

    if wrap_width == 0 {
        return vec![Line::default(); logical_lines.len().max(1)];
    }

    let mut result = Vec::new();

    for logical_line in logical_lines {
        if result.len() >= limit {
            break;
        }
        let visual_lines =
            crate::utils::text::wrap_spans_for_budgets(&logical_line, wrap_width, wrap_width);
        for vline in visual_lines {
            let paint_spans: Vec<crate::render::text::Span<'static>> = vline
                .into_iter()
                .map(|s| {
                    let content = crate::utils::text::strip_controls(s.content.as_ref());
                    crate::render::text::Span::styled(
                        content.into_owned(),
                        to_cell_style_with_terminal_bg(base_style.patch(s.style), terminal_bg),
                    )
                })
                .collect();
            result.push(Line::from(paint_spans));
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
    effective_rrect: crate::render::layout::Rect,
    dy: u16,
    dx: u16,
) {
    let temp_h = effective_rrect.height;
    if width == 0 || temp_h == 0 {
        return;
    }

    let temp_area = crate::render::layout::Rect::new(0, 0, width, temp_h);
    let mut temp_buf = Buffer::empty(temp_area);
    // Paragraph leaves cells outside its graphemes untouched. Mark those cells so copying the
    // clipped result preserves the same transparency instead of replacing the underlay with the
    // temporary buffer's blank initialization. Plain text strips control characters before this
    // path, so NUL cannot collide with a rendered glyph.
    const UNTOUCHED: &str = "\0";
    for cell in temp_buf.as_mut_slice() {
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
                let saved_bg = (dst_cell.bg, dst_cell.solid_background);
                *dst_cell = cell.clone();
                if dst_cell.bg == crate::render::style::Color::Reset {
                    (dst_cell.bg, dst_cell.solid_background) = saved_bg;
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
    limit: usize,
) -> Vec<Vec<crate::render::text::Span<'a>>> {
    let mut lines = Vec::new();
    let mut current_line = Vec::new();

    for span in spans {
        let s_content = span.content.as_ref();
        for (i, part) in s_content.split('\n').enumerate() {
            if i > 0 {
                lines.push(current_line);
                if lines.len() == limit {
                    return lines;
                }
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
                        current_line.push(crate::render::text::Span::styled(
                            &part[segment_start..byte],
                            to_cell_style_with_terminal_bg(cell_style, terminal_bg),
                        ));
                    }
                    segment_start = byte + ch.len_utf8();
                }
                if segment_start < part.len() {
                    current_line.push(crate::render::text::Span::styled(
                        &part[segment_start..],
                        to_cell_style_with_terminal_bg(cell_style, terminal_bg),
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
    use crate::backend::terminal::Terminal;
    use crate::backend::terminal::TestBackend;
    use crate::render::style::Color as RColor;

    use super::{TextRenderCtx, display_width, render_text, split_styled_lines, surely_fits};
    use crate::render::common::{blend_paint_over_cell, to_buffer_rect};
    use crate::style::{Color, Paint, Rect, Span, Style};
    use crate::widgets::Overflow;

    #[test]
    fn split_styled_lines_preserves_newline_boundaries() {
        let spans = [Span::from("first\nsecond"), Span::from("\nthird")];
        let lines = split_styled_lines(&spans, Style::default(), None, usize::MAX);

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), 1);
        assert_eq!(lines[0][0].content.as_ref(), "first");
        assert_eq!(lines[1].len(), 1);
        assert_eq!(lines[1][0].content.as_ref(), "second");
        assert_eq!(lines[2].len(), 1);
        assert_eq!(lines[2][0].content.as_ref(), "third");
        let visible = split_styled_lines(&spans, Style::default(), None, 2);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[1][0].content.as_ref(), "second");
    }

    #[test]
    fn split_styled_lines_keeps_empty_middle_lines() {
        let spans = [Span::from("a\n\nb")];
        let lines = split_styled_lines(&spans, Style::default(), None, usize::MAX);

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
                        rrect: to_buffer_rect(rect),
                        clip_rect: None,
                        terminal_bg: None,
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
    fn labels_that_do_not_fit_keep_their_layout() {
        // The letters of the ligature take a column each, the Khmer sign three.
        // A wide glyph has no place in one column, so the next one is painted.
        for (text, width, overflow, expected) in [
            ("\u{644}\u{627}", 1, Overflow::Wrap, ["\u{644}", "\u{627}"]),
            ("\u{17d8}a", 3, Overflow::Wrap, ["\u{17d8}", "a"]),
            ("🚀é", 1, Overflow::Clip, ["é", " "]),
            ("éa", 1, Overflow::Ellipsis, ["…", " "]),
        ] {
            let rect = Rect {
                x: 0,
                y: 0,
                w: width,
                h: 2,
            };
            let ctx = TextRenderCtx {
                rect,
                rrect: to_buffer_rect(rect),
                clip_rect: None,
                terminal_bg: None,
            };
            let mut terminal = Terminal::new(TestBackend::new(rect.w, rect.h)).unwrap();
            terminal
                .draw(|f| render_text(f, &[Span::from(text)], Style::default(), overflow, ctx))
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert_eq!([0, 1].map(|y| buffer[(0, y)].symbol()), expected, "{text}");
        }
    }

    #[test]
    fn no_character_is_wider_than_the_label_bound() {
        // A Unicode update can widen a character. Its label would lose text.
        for ch in (' '..=char::MAX).filter(|ch| !ch.is_control()) {
            let mut bytes = [0; 4];
            let text = ch.encode_utf8(&mut bytes);
            let width = display_width(text) as u16;
            assert!(width == 0 || !surely_fits(text, width - 1), "{ch:?}");
        }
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
        let render = |full: Rect, content: &str| {
            let backend = TestBackend::new(visible.w, visible.h);
            let mut terminal = Terminal::new(backend).expect("terminal should init");
            terminal
                .draw(|f| {
                    for cell in f.buffer_mut().as_mut_slice() {
                        cell.set_symbol("─");
                    }
                    render_text(
                        f,
                        &[Span::from(content.to_owned())],
                        Style::default(),
                        Overflow::Wrap,
                        TextRenderCtx {
                            rect: full,
                            rrect: to_buffer_rect(visible),
                            clip_rect: Some(visible),
                            terminal_bg: None,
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

        assert_eq!(render(full, "x"), ["x────", "─────"]);
        assert_eq!(render(full, ""), ["─────", "─────"]);

        // The clipped top row still contributes to the wrap offset. Blank
        // lines and the space after a short line must preserve the backdrop.
        let above = Rect {
            y: -1,
            h: 3,
            ..visible
        };
        assert_eq!(render(above, "top\n\nx\nunused"), ["─────", "x────"]);
        assert_eq!(render(above, "abcdef\nx"), ["f────", "x────"]);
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
                for cell in f.buffer_mut().as_mut_slice() {
                    cell.bg = panel_bg;
                }
                render_text(
                    f,
                    &spans,
                    Style::new().fg(alpha_fg),
                    Overflow::Clip,
                    TextRenderCtx {
                        rect,
                        rrect: to_buffer_rect(rect),
                        clip_rect: None,
                        terminal_bg: Some(terminal_bg),
                    },
                );
            })
            .expect("draw should succeed");

        let cell = &terminal.backend().buffer()[(0, 0)];
        let expected = blend_paint_over_cell(alpha_fg, panel_bg);
        let fallback = blend_paint_over_cell(alpha_fg, RColor::Rgb(0x23, 0x23, 0x29));

        assert_eq!(cell.symbol(), "a");
        assert_eq!(cell.bg, panel_bg);
        assert_eq!(Some(cell.fg), expected);
        assert_ne!(Some(cell.fg), fallback);
    }

    #[test]
    fn alpha_text_respects_later_writes_to_either_half_of_a_wide_glyph() {
        let alpha = Style::new().fg(Paint::rgba(255, 255, 255, 128));
        let plain = Style::default();
        for (under, over) in [(alpha, plain), (plain, alpha)] {
            let rect = Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 1,
            };
            let mut buf = super::Buffer::empty(to_buffer_rect(rect));
            let mut frame = crate::render::Frame::new(&mut buf);
            for (x, text, style) in [(0, "你界", under), (1, "ab", over)] {
                let rect = Rect {
                    x,
                    w: rect.w - x as u16,
                    ..rect
                };
                render_text(
                    &mut frame,
                    &[Span::from(text)],
                    style,
                    Overflow::Clip,
                    TextRenderCtx {
                        rect,
                        rrect: to_buffer_rect(rect),
                        clip_rect: None,
                        terminal_bg: Some(Color::Black),
                    },
                );
            }
            buf.normalize(buf.area());
            let row: String = buf.as_slice().iter().map(|cell| cell.symbol()).collect();
            assert_eq!(row, " ab ");
        }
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
                for cell in f.buffer_mut().as_mut_slice() {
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
                        rrect: to_buffer_rect(rect),
                        clip_rect: None,
                        terminal_bg: Some(Color::Rgb(0x23, 0x23, 0x29)),
                    },
                );
            })
            .expect("draw should succeed");

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "你");
        assert_eq!(buffer[(1, 0)].symbol(), " ");
        assert_eq!(buffer[(2, 0)].symbol(), "a");
    }

    #[test]
    fn wrapped_text_stops_at_the_visible_line_limit() {
        let wrapping_body = (0..64)
            .map(|_| "alpha beta gamma")
            .collect::<Vec<_>>()
            .join("\n");
        let wrapping_spans = [Span::from(wrapping_body)];

        let wrapped = super::wrap_text_spans(&wrapping_spans, Style::default(), 5, None, 4);
        assert_eq!(wrapped.len(), 6);
        let texts: Vec<String> = wrapped
            .iter()
            .take(4)
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        assert_eq!(texts, ["alpha", "beta ", "gamma", "alpha"]);

        let single_limit = super::wrap_text_spans(&wrapping_spans, Style::default(), 5, None, 1);
        assert_eq!(single_limit.len(), 3);

        let wrapped_lipan = super::wrap_text_spans_lipan(&wrapping_spans, Style::default(), 5, 4);
        assert_eq!(wrapped_lipan.len(), 6);

        let short_body = (0..64)
            .map(|i| format!("r{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let short_spans = [Span::from(short_body)];
        let short_wrapped = super::wrap_text_spans(&short_spans, Style::default(), 10, None, 4);
        assert_eq!(short_wrapped.len(), 4);
        let short_lipan = super::wrap_text_spans_lipan(&short_spans, Style::default(), 10, 4);
        assert_eq!(short_lipan.len(), 4);
    }
}
