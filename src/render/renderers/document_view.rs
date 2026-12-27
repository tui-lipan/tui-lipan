//! Renderer for [`DocumentView`](crate::widgets::DocumentView).

use std::borrow::Cow;
use std::fmt::Write as _;

use crate::render::buffer::Buffer;
use crate::render::primitives::Widget;
use crate::render::text::Span;
use unicode_width::UnicodeWidthStr;

use crate::app::ContrastPolicy;
use crate::render::common::{
    DEFAULT_SCROLLBAR_THUMB, IntegratedScrollbarAppearance, InteractiveStyleState,
    ScrollbarAppearance, ScrollbarScrollState, calculate_visible_borders, fill_rect_clipped_style,
    integrated_hscrollbar_track_char, integrated_vscrollbar_track_char, render_hscrollbar,
    render_integrated_hscrollbar, render_integrated_scrollbar, render_vscrollbar,
    resolve_interactive_style, resolve_scrollbar_thumb_style, style_paints_bg, to_buffer_rect,
    to_cell_style,
};
use crate::render::tree::{FrameIntegratedHTrack, FrameIntegratedVTrack};
use crate::style::resolve::{
    resolve_base_style, resolve_focus_style_defaults, resolve_scrollbar_theme,
};
use crate::style::{Rect, ScrollbarVariant, Style, Theme, ThemeRole, resolve_slot};
use crate::widgets::ColumnAlign;
use crate::widgets::DocumentLineNumberMode;
use crate::widgets::document_view::node::{
    DocumentTableRectSelection, DocumentViewNode, DocumentVisualLine, TableBorderKind,
    VisualLineKind, span_width, visual_line_render_prefix_bytes,
};
use crate::widgets::table::{TableBorderLineKind, table_border_glyphs, write_table_border_line};

const SPACES_CHUNK: &str = "                                                                ";
const HORIZ_RULES_CHUNK: &str = "────────────────────────────────────────────────────────────────";
const TOP_HALVES_CHUNK: &str = "▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄";
const BOTTOM_HALVES_CHUNK: &str =
    "▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀";

#[inline]
fn emit_repeated_chunk(
    chunk: &'static str,
    unit_bytes: usize,
    mut count: usize,
    mut emit: impl FnMut(&'static str),
) {
    let chunk_units = chunk.len() / unit_bytes;
    while count > 0 {
        let take = count.min(chunk_units);
        emit(&chunk[..take * unit_bytes]);
        count -= take;
    }
}

#[inline]
fn emit_repeated_spaces(count: usize, emit: impl FnMut(&'static str)) {
    emit_repeated_chunk(SPACES_CHUNK, 1, count, emit);
}

#[inline]
fn emit_repeated_rules(count: usize, emit: impl FnMut(&'static str)) {
    emit_repeated_chunk(HORIZ_RULES_CHUNK, '─'.len_utf8(), count, emit);
}

#[inline]
fn emit_repeated_top_halves(count: usize, emit: impl FnMut(&'static str)) {
    emit_repeated_chunk(TOP_HALVES_CHUNK, '▄'.len_utf8(), count, emit);
}

#[inline]
fn emit_repeated_bottom_halves(count: usize, emit: impl FnMut(&'static str)) {
    emit_repeated_chunk(BOTTOM_HALVES_CHUNK, '▀'.len_utf8(), count, emit);
}

struct LineSpanPainter<'a> {
    buf: &'a mut Buffer,
    y: u16,
    x: u16,
    max_x: u16,
    h_skip: usize,
    clip_skip: usize,
    has_post_h_scroll_content: bool,
}

impl<'a> LineSpanPainter<'a> {
    #[inline]
    fn new(
        buf: &'a mut Buffer,
        area: crate::render::layout::Rect,
        h_skip: usize,
        clip_skip: usize,
    ) -> Self {
        Self {
            buf,
            y: area.y,
            x: area.x,
            max_x: area.x.saturating_add(area.width),
            h_skip,
            clip_skip,
            has_post_h_scroll_content: false,
        }
    }

    #[inline]
    fn paint(&mut self, mut text: &str, style: crate::render::style::Style) {
        if text.is_empty() {
            return;
        }
        if self.h_skip > 0 {
            let content_width = UnicodeWidthStr::width(text);
            if self.h_skip >= content_width {
                self.h_skip -= content_width;
                return;
            }
            let start = crate::utils::text::byte_at_col(text, self.h_skip);
            self.h_skip = 0;
            text = &text[start..];
            if text.is_empty() {
                return;
            }
        }
        self.has_post_h_scroll_content = true;
        if self.x >= self.max_x {
            return;
        }
        if self.clip_skip > 0 {
            let content_width = UnicodeWidthStr::width(text);
            if self.clip_skip >= content_width {
                self.clip_skip -= content_width;
                return;
            }
            let start = crate::utils::text::byte_at_col(text, self.clip_skip);
            self.clip_skip = 0;
            text = &text[start..];
            if text.is_empty() {
                return;
            }
        }
        let remaining = self.max_x.saturating_sub(self.x);
        if remaining == 0 {
            return;
        }
        let span = Span::styled(Cow::Borrowed(text), style);
        let (next_x, _) = self.buf.set_span(self.x, self.y, &span, remaining);
        if next_x == self.x {
            if UnicodeWidthStr::width(text) > 0 {
                self.x = self.max_x;
            }
            return;
        }
        self.x = next_x;
    }
}

/// Overrides for painting a `DocumentView`'s inner content into an overscanned pixel-scroll
/// surface (chrome-less, with shifted row/column offsets).
#[derive(Clone, Copy, Debug)]
pub(crate) struct DocumentViewContentOverride {
    pub scroll_offset: usize,
    pub h_scroll_offset: usize,
    pub skip_gutter: bool,
}

pub(crate) struct DocumentViewRenderCtx<'a> {
    #[cfg(feature = "image")]
    pub images: Option<(
        crate::core::node::NodeId,
        &'a mut super::image::ImagePaintState,
    )>,
    pub rect: Rect,
    pub clip_bounds: Option<Rect>,
    pub is_focused: bool,
    pub is_hovered: bool,
    pub scrollbar_focus_override: bool,
    /// Integrated scrollbar tracks on the first ancestor `Frame` that exposes an
    /// edge, for a borderless DocumentView. `None` when the widget draws its own
    /// border or no such ancestor exists.
    pub parent_integrated_v: Option<FrameIntegratedVTrack>,
    pub parent_integrated_h: Option<FrameIntegratedHTrack>,
    pub theme: &'a Theme,
    pub copy_feedback_style: Option<Style>,
    #[cfg(feature = "diff-view")]
    pub hover_mouse_pos: Option<(u16, u16)>,
    pub content_override: Option<DocumentViewContentOverride>,
}

/// Render a `DocumentView` node to the terminal frame.
pub(crate) fn render_document_view(
    f: &mut crate::render::Frame,
    node: &DocumentViewNode,
    ctx: DocumentViewRenderCtx<'_>,
) {
    let DocumentViewRenderCtx {
        #[cfg(feature = "image")]
        mut images,
        rect,
        clip_bounds,
        is_focused,
        is_hovered,
        scrollbar_focus_override,
        parent_integrated_v,
        parent_integrated_h,
        theme,
        copy_feedback_style,
        #[cfg(feature = "diff-view")]
        hover_mouse_pos,
        content_override,
    } = ctx;
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    let clip = clip_bounds.unwrap_or(rect);
    let visible_rect = rect.intersection(&clip);
    if visible_rect.w == 0 || visible_rect.h == 0 {
        return;
    }

    let style = resolve_base_style(theme, node.style);
    let hover_style = resolve_slot(theme, ThemeRole::Hover, &node.hover_style);
    let focus_style = resolve_slot(theme, ThemeRole::Focus, &node.focus_style);
    let focus_content_style =
        resolve_focus_style_defaults(theme, node.focus_content_style, theme.document_view.focus);
    let selection_style = resolve_slot(theme, ThemeRole::TextSelection, &node.selection_style);
    let selection_style = copy_feedback_style
        .map(|flash| selection_style.patch(flash))
        .unwrap_or(selection_style);
    let (scrollbar_thumb_style, scrollbar_thumb_focus_style, scrollbar_track_style) =
        resolve_scrollbar_theme(
            theme,
            node.scrollbar_thumb_style,
            node.scrollbar_thumb_focus_style,
            node.scrollbar_track_style,
        );

    let chrome_style = resolve_interactive_style(
        style,
        focus_style,
        hover_style,
        Style::default(),
        InteractiveStyleState {
            is_focused,
            is_hovered,
            is_disabled: false,
            policy: ContrastPolicy::Off,
        },
    );
    let content_style = resolve_interactive_style(
        style,
        focus_content_style,
        hover_style,
        Style::default(),
        InteractiveStyleState {
            is_focused,
            is_hovered,
            is_disabled: false,
            policy: ContrastPolicy::Off,
        },
    );

    // ── Background ──────────────────────────────────────────────────────
    if style_paints_bg(chrome_style) {
        fill_rect_clipped_style(
            f,
            visible_rect,
            Style {
                bg: chrome_style.bg,
                ..Style::default()
            },
            Some(clip),
            None,
        );
    }

    // ── Border rendering ────────────────────────────────────────────────
    let content_only = content_override.is_some();
    let border = !content_only && node.border;
    let border_style = node.border_style;
    if border {
        let mut border_type = border_style;
        if is_hovered && let Some(bt) = node.hover_border_style {
            border_type = bt;
        }
        let borders = calculate_visible_borders(rect, clip_bounds);
        let block = crate::render::primitives::Block::default()
            .borders(borders, border_type)
            .style(to_cell_style(chrome_style));
        block.render(to_buffer_rect(rect), f.buffer_mut());
    }

    // ── Inner rect (after border + padding) ─────────────────────────────
    let inner = if content_only {
        rect
    } else {
        rect.inner(border, node.padding)
    };
    if inner.w == 0 || inner.h == 0 {
        return;
    }

    let skip_gutter = content_override.is_some_and(|over| over.skip_gutter);
    let gutter_base = if skip_gutter {
        0
    } else {
        node.gutter_base_width()
    };
    let gutter = if skip_gutter { 0 } else { node.gutter_width() };

    // ── Scrollbar space calculation ─────────────────────────────────────
    // An integrated scrollbar draws on chrome that already exists: this widget's
    // own border, or the first ancestor `Frame` that exposes an edge for it.
    let is_v_integrated = matches!(node.scrollbar_variant, ScrollbarVariant::Integrated)
        && (border || parent_integrated_v.is_some());
    let scrollbar_cols: u16 = if !content_only && node.scrollbar && !is_v_integrated {
        1u16.saturating_add(node.scrollbar_gap)
    } else {
        0
    };

    let content_w = inner
        .w
        .saturating_sub(gutter)
        .saturating_sub(scrollbar_cols);
    let h_scrollbar_visible = !content_only
        && node.h_scrollbar
        && !node.wrap
        && (node.max_line_width as usize) > (content_w as usize);
    let is_h_integrated = matches!(node.h_scrollbar_variant, ScrollbarVariant::Integrated)
        && (border || parent_integrated_h.is_some());

    let mut viewport_h = inner.h as usize;
    if h_scrollbar_visible && !is_h_integrated {
        viewport_h = viewport_h.saturating_sub(1);
    }

    let content_x = inner.x.saturating_add(gutter as i16);
    let content_bg_x = content_x;

    // ── Selection range ─────────────────────────────────────────────────
    let linear_selection_range = node
        .selection_anchor
        .map(|anchor| {
            if anchor <= node.selection_cursor {
                (anchor, node.selection_cursor)
            } else {
                (node.selection_cursor, anchor)
            }
        })
        .filter(|(s, e)| s != e);

    let offset = content_override.map_or(node.scroll_offset, |over| over.scroll_offset);
    let h_offset = content_override.map_or(node.h_scroll_offset, |over| over.h_scroll_offset);
    let vis_lines = &node.visual_cache.lines;
    let clip_rrect = to_buffer_rect(clip);
    let h_skip_cols = if h_offset > 0 && !node.wrap {
        h_offset
    } else {
        0
    };
    let builtin_gutter_style = if node.gutter_lines.is_none() && node.line_numbers && gutter > 0 {
        to_cell_style(built_in_line_number_style(
            content_style,
            node.line_number_style,
        ))
    } else {
        crate::render::style::Style::default()
    };

    // Reused scratch buffers across all visible rows (0 capacity / 0 allocs unless used).
    let mut border_scratch = String::new();
    let mut line_num_scratch = String::new();
    let mut table_ranges_scratch: Vec<(usize, usize)> = Vec::new();
    let mut table_locals_scratch: Vec<Option<(usize, usize)>> = Vec::new();
    let mut cuts_scratch: Vec<usize> = Vec::new();

    // ── Content lines ───────────────────────────────────────────────────
    for row in 0..viewport_h {
        let vi = offset + row;
        if vi >= vis_lines.len() {
            break;
        }
        let y = inner.y.saturating_add(row as i16);
        if y < clip.y || y >= clip.y.saturating_add(clip.h as i16) {
            continue;
        }

        let vline = &vis_lines[vi];

        // Gutter (custom or line numbers)
        if let Some(custom_gutter) = node.gutter_lines.as_deref() {
            // Custom gutter: render per-source-line spans; empty for continuation lines
            if gutter > 0 {
                let gutter_area = crate::render::layout::Rect::new(
                    inner.x.max(0) as u16,
                    y.max(0) as u16,
                    gutter.min(inner.w),
                    1,
                );
                let is_continuation = matches!(
                    vline.kind,
                    VisualLineKind::Text {
                        continuation: true,
                        ..
                    } | VisualLineKind::CodeBlockChrome { .. }
                        | VisualLineKind::ImageRow { .. }
                );
                let is_synthetic_padding_line = matches!(
                    vline.kind,
                    VisualLineKind::Text {
                        continuation: true,
                        ref spans,
                        ..
                    } if spans.is_empty()
                );
                if let Some(line_spans) = custom_gutter.get(vline.source_line) {
                    if !is_continuation {
                        paint_custom_gutter_row(
                            f.buffer_mut(),
                            gutter_area,
                            line_spans,
                            node.gutter_gap,
                        );
                    } else {
                        paint_blank_custom_gutter_row(
                            f.buffer_mut(),
                            gutter_area,
                            line_spans,
                            gutter,
                            node.gutter_gap,
                            if is_synthetic_padding_line {
                                node.split_wrap_padding_gutter_style
                            } else {
                                None
                            },
                        );
                    }
                }
            }
        } else if node.line_numbers && gutter > 0 {
            let (source_num, is_continuation) = match node.line_number_mode {
                DocumentLineNumberMode::Visual => (vi + 1, false),
                DocumentLineNumberMode::Source => (
                    vline.source_line + 1,
                    is_source_mode_continuation(vis_lines, vi, offset),
                ),
            };
            let gutter_area = crate::render::layout::Rect::new(
                inner.x.max(0) as u16,
                y.max(0) as u16,
                gutter.min(inner.w),
                1,
            );
            let buf = f.buffer_mut();
            let clipped_gutter = gutter_area.intersection(buf.area());
            if !clipped_gutter.is_empty() {
                let mut painter = LineSpanPainter::new(buf, clipped_gutter, 0, 0);
                if is_continuation {
                    emit_repeated_spaces(gutter as usize, |spaces| {
                        painter.paint(spaces, builtin_gutter_style);
                    });
                } else {
                    write_built_in_line_number_gutter_text(
                        &mut line_num_scratch,
                        source_num,
                        gutter_base,
                        node.gutter_gap,
                        node.line_number_separator,
                        node.line_number_content_gap,
                    );
                    painter.paint(line_num_scratch.as_str(), builtin_gutter_style);
                }
            }
        }

        #[cfg(feature = "image")]
        if let VisualLineKind::ImageRow {
            preview,
            row: image_row,
        } = &vline.kind
        {
            // Paint once, even when the image starts above the viewport or ancestor clip.
            let viewport = Rect {
                x: content_x,
                y: inner.y,
                w: content_w,
                h: viewport_h as u16,
            }
            .intersection(&clip);
            if *image_row == 0 || y == viewport.y {
                let shift = if node.wrap {
                    0
                } else {
                    h_offset.min(i16::MAX as usize) as i16
                };
                let bounds = Rect {
                    x: content_x.saturating_sub(shift),
                    y: y.saturating_sub_unsigned(*image_row),
                    w: preview.width,
                    h: preview.height,
                };
                if let Some((owner, paint)) = &mut images {
                    super::image::render_image(
                        f,
                        *owner,
                        &preview.image.node,
                        theme,
                        bounds,
                        Some(viewport),
                        paint,
                    );
                } else {
                    super::image::render_document_cells(f, preview, bounds, viewport);
                }
            }
            continue;
        }

        // Content
        let avail_w = content_w;
        let content_area =
            crate::render::layout::Rect::new(content_x.max(0) as u16, y.max(0) as u16, avail_w, 1);
        let content_bg_area = crate::render::layout::Rect::new(
            content_bg_x.max(0) as u16,
            y.max(0) as u16,
            avail_w,
            1,
        );
        if content_area.width == 0 {
            continue;
        }

        #[cfg(feature = "diff-view")]
        let context_separator_hover_style = hover_mouse_pos.and_then(|(mx, my)| {
            let mx = mx as i16;
            let my = my as i16;
            let right = content_bg_x.saturating_add(avail_w as i16);
            if my == y && mx >= content_bg_x && mx < right {
                diff_context_separator_hover_style(
                    node.diff_context_separator_click.as_ref(),
                    vline.source_line,
                )
            } else {
                None
            }
        });
        #[cfg(not(feature = "diff-view"))]
        let context_separator_hover_style: Option<Style> = None;

        let line_start = node.visual_cache.line_starts.get(vi).copied().unwrap_or(0);
        let line_len = node.visual_cache.line_lengths.get(vi).copied().unwrap_or(0);

        let mut row_bg = if node.highlight_full_width
            && !matches!(
                vline.kind,
                VisualLineKind::CodeLine { .. } | VisualLineKind::CodeBlockChrome { .. }
            ) {
            full_row_bg_style_for_line(
                vline,
                content_style,
                &node.doc_styles,
                content_area.width as usize,
                &mut border_scratch,
            )
            .or_else(|| split_wrap_padding_row_bg_style(vline, node.split_wrap_padding_style))
        } else {
            None
        };

        if let Some(hover_style) = context_separator_hover_style {
            row_bg = row_bg_from_hover_style(hover_style).or(row_bg);
        }

        if let Some(row_bg) = row_bg {
            crate::render::primitives::Block::default()
                .style(to_cell_style(row_bg))
                .render(content_bg_area, f.buffer_mut());
        }

        let effective_content_area = content_area.intersection(clip_rrect);
        if effective_content_area.width == 0 || effective_content_area.height == 0 {
            continue;
        }

        let clip_skip = usize::from(effective_content_area.x.saturating_sub(content_area.x));
        let mut linear_range_buf = [(0usize, 0usize); 1];
        let selection_ranges: &[(usize, usize)] =
            if let Some(table_sel) = &node.table_rect_selection {
                fill_table_selection_ranges_for_line(
                    vline,
                    line_start,
                    table_sel,
                    &mut table_locals_scratch,
                    &mut table_ranges_scratch,
                );
                &table_ranges_scratch
            } else if let Some(range) = linear_selection_range {
                let line_end = line_start.saturating_add(line_len);
                if range.1 > line_start && range.0 < line_end {
                    linear_range_buf[0] = range;
                    &linear_range_buf
                } else {
                    &[]
                }
            } else {
                &[]
            };

        let mut painter = LineSpanPainter::new(
            f.buffer_mut(),
            effective_content_area,
            h_skip_cols,
            clip_skip,
        );

        let mut selection = LineSelection {
            prefix_remaining: visual_line_render_prefix_bytes(vline),
            cursor: line_start,
            end: line_start.saturating_add(line_len),
            ranges: selection_ranges,
            style: selection_style,
            cuts: &mut cuts_scratch,
            whole_row: matches!(vline.kind, VisualLineKind::SourceBlockRow { .. }),
        };
        visit_line_segments(
            vline,
            content_style,
            &node.doc_styles,
            content_area.width as usize,
            &mut border_scratch,
            |text, style| {
                let style = match context_separator_hover_style {
                    Some(hover) => style.patch(hover),
                    None => style,
                };
                selection.paint(text, style, &mut painter);
            },
        );

        // Mirror TextArea: for empty lines within a linear selection that extends past
        // this line, append a highlighted space to represent the selected newline.
        // Skip excluded source lines (e.g. diff filler lines).
        if !painter.has_post_h_scroll_content
            && line_len == 0
            && !matches!(vline.kind, VisualLineKind::CodeBlockChrome { .. })
            && node.table_rect_selection.is_none()
            && let Some((sel_start, sel_end)) = linear_selection_range
            && sel_start <= line_start
            && sel_end > line_start
        {
            let line_selection_excluded = node
                .copy_excluded_source_lines
                .as_deref()
                .is_some_and(|excl| excl.contains(&vline.source_line));
            if !line_selection_excluded {
                // `has_post_h_scroll_content` is false, so `h_skip` was already applied to
                // original segments; the synthetic newline cell starts at column 0 of the
                // post-h-scroll line and only obeys `clip_skip`.
                painter.h_skip = 0;
                painter.paint(" ", to_cell_style(content_style.patch(selection_style)));
            }
        }
    }

    // ── Vertical scrollbar ──────────────────────────────────────────────
    // When scrollbar_focus_override is set (single-scrollbar DiffView with
    // sibling pane focused), use the focus thumb style for the scrollbar.
    let effective_thumb_style = if scrollbar_focus_override {
        scrollbar_thumb_focus_style.or(scrollbar_thumb_style)
    } else {
        scrollbar_thumb_style
    };

    let v_scrollbar_needed =
        !content_only && node.scrollbar && node.total_visual_lines > viewport_h;
    if v_scrollbar_needed {
        let thumb = node.scrollbar_thumb.unwrap_or(DEFAULT_SCROLLBAR_THUMB);
        let thumb_style = resolve_scrollbar_thumb_style(
            is_focused,
            effective_thumb_style,
            scrollbar_thumb_focus_style,
        );
        let track_style = scrollbar_track_style;

        if is_v_integrated {
            // Integrated: render on the right border column, or on the ancestor
            // frame edge hosting it when this DocumentView is borderless.
            let sb_rect = Rect {
                x: parent_integrated_v
                    .map(|p| p.track_x)
                    .unwrap_or_else(|| rect.x.saturating_add(rect.w.saturating_sub(1) as i16)),
                y: inner.y,
                w: 1,
                h: viewport_h as u16,
            };
            let track_fallback = parent_integrated_v
                .map(|p| p.border_style_fallback)
                .unwrap_or(border_style);
            let mut v_scratch = [0u8; 4];
            let border_char = integrated_vscrollbar_track_char(
                parent_integrated_v.and_then(|p| p.track_glyph),
                track_fallback,
                &mut v_scratch,
            );
            // An ancestor frame's border column sits outside this widget's clip.
            // Keep the vertical clipping, but move the band onto the track.
            let sb_clip = match parent_integrated_v {
                Some(_) => {
                    let track = to_buffer_rect(sb_rect);
                    crate::render::layout::Rect {
                        x: track.x,
                        width: track.width,
                        ..clip_rrect
                    }
                }
                None => clip_rrect,
            };
            render_integrated_scrollbar(
                f,
                sb_rect,
                ScrollbarScrollState {
                    offset,
                    visible: viewport_h,
                    total: node.total_visual_lines,
                },
                IntegratedScrollbarAppearance {
                    thumb_char: thumb,
                    border_char,
                    base_style: parent_integrated_v
                        .map(|p| p.track_style)
                        .unwrap_or(chrome_style),
                    thumb_style,
                    track_style,
                    clip_rect: Some(sb_clip),
                    metrics_cache: None,
                },
            );
        } else {
            // Standalone: render in its own column
            let sb_rect = Rect {
                x: inner.x.saturating_add(inner.w.saturating_sub(1) as i16),
                y: inner.y,
                w: 1,
                h: viewport_h as u16,
            };
            render_vscrollbar(
                f,
                sb_rect,
                ScrollbarScrollState {
                    offset,
                    visible: viewport_h,
                    total: node.total_visual_lines,
                },
                ScrollbarAppearance {
                    thumb_char: thumb,
                    thumb_style,
                    track_style,
                    clip_rect: Some(clip_rrect),
                    metrics_cache: None,
                },
            );
        }
    }

    // ── Horizontal scrollbar ────────────────────────────────────────────
    if h_scrollbar_visible && content_w > 0 {
        let total_cols = node.max_line_width as usize;
        let visible_cols = content_w as usize;
        let h_thumb = node.h_scrollbar_thumb.unwrap_or(DEFAULT_SCROLLBAR_THUMB);
        let h_thumb_style = resolve_scrollbar_thumb_style(
            is_focused,
            effective_thumb_style,
            scrollbar_thumb_focus_style,
        );
        let h_track_style = scrollbar_track_style;

        if is_h_integrated {
            // Integrated: render on the bottom border row, or on the ancestor
            // frame edge hosting it when this DocumentView is borderless.
            let sb_rect = Rect {
                x: content_x,
                y: parent_integrated_h
                    .map(|p| p.track_y)
                    .unwrap_or_else(|| rect.y.saturating_add(rect.h.saturating_sub(1) as i16)),
                w: content_w,
                h: 1,
            };
            let track_fallback = parent_integrated_h
                .map(|p| p.border_style_fallback)
                .unwrap_or(border_style);
            let mut h_scratch = [0u8; 4];
            let border_char = integrated_hscrollbar_track_char(
                parent_integrated_h.and_then(|p| p.track_glyph),
                track_fallback,
                &mut h_scratch,
            );
            let sb_clip = match parent_integrated_h {
                Some(_) => {
                    let track = to_buffer_rect(sb_rect);
                    crate::render::layout::Rect {
                        y: track.y,
                        height: track.height,
                        ..clip_rrect
                    }
                }
                None => clip_rrect,
            };
            render_integrated_hscrollbar(
                f,
                sb_rect,
                ScrollbarScrollState {
                    offset: h_offset,
                    visible: visible_cols,
                    total: total_cols,
                },
                IntegratedScrollbarAppearance {
                    thumb_char: h_thumb,
                    border_char,
                    base_style: parent_integrated_h
                        .map(|p| p.track_style)
                        .unwrap_or(chrome_style),
                    thumb_style: h_thumb_style,
                    track_style: h_track_style,
                    clip_rect: Some(sb_clip),
                    metrics_cache: None,
                },
            );
        } else {
            // Standalone: render in its own row below content
            let sb_rect = Rect {
                x: content_x,
                y: inner.y.saturating_add(viewport_h as i16),
                w: content_w,
                h: 1,
            };
            render_hscrollbar(
                f,
                sb_rect,
                ScrollbarScrollState {
                    offset: h_offset,
                    visible: visible_cols,
                    total: total_cols,
                },
                ScrollbarAppearance {
                    thumb_char: h_thumb,
                    thumb_style: h_thumb_style,
                    track_style: h_track_style,
                    clip_rect: Some(clip_rrect),
                    metrics_cache: None,
                },
            );
        }
    }
}

#[cfg(test)]
fn render_single_line_spans(
    buf: &mut Buffer,
    area: crate::render::layout::Rect,
    spans: &[Span<'_>],
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let mut painter = LineSpanPainter::new(buf, area, 0, 0);
    for span in spans {
        painter.paint(span.content.as_ref(), span.style);
    }
}

fn is_source_mode_continuation(
    vis_lines: &[DocumentVisualLine],
    visual_idx: usize,
    first_visible_idx: usize,
) -> bool {
    let Some(curr) = vis_lines.get(visual_idx) else {
        return false;
    };
    // Code-block chrome shares its source line with the code but never shows it.
    if curr.kind.is_chrome() {
        return true;
    }
    visual_idx > first_visible_idx
        && vis_lines
            .get(visual_idx - 1)
            .is_some_and(|prev| prev.source_line == curr.source_line && !prev.kind.is_chrome())
}

fn full_row_bg_style_for_line(
    vline: &DocumentVisualLine,
    base_style: Style,
    doc_styles: &crate::widgets::document_view::DocumentStyles,
    rule_width: usize,
    border_scratch: &mut String,
) -> Option<Style> {
    let mut anchor_bg: Option<crate::style::Paint> = None;
    let mut dominant: Option<(crate::style::Paint, usize)> = None;
    visit_line_segments(
        vline,
        base_style,
        doc_styles,
        rule_width,
        border_scratch,
        |text, style| {
            if anchor_bg.is_none() && text.is_empty() && style_paints_bg(style) {
                anchor_bg = style.bg;
                return;
            }
            if anchor_bg.is_some() {
                return;
            }
            let Some(bg) = style.bg else {
                return;
            };
            let w = UnicodeWidthStr::width(text);
            if w == 0 {
                return;
            }
            match dominant {
                Some((_, dw)) if dw >= w => {}
                _ => dominant = Some((bg, w)),
            }
        },
    );

    let bg = anchor_bg.or_else(|| dominant.map(|(bg, _)| bg))?;
    Some(Style {
        bg: Some(bg),
        ..Style::default()
    })
}

#[cfg(feature = "diff-view")]
fn diff_context_separator_hover_style(
    config: Option<&crate::widgets::DiffContextSeparatorClickConfig>,
    source_line: usize,
) -> Option<Style> {
    let config = config?;
    config.events_by_source_line.get(source_line)?.as_ref()?;
    let style = config.hover_style?;
    (!style.is_empty()).then_some(style)
}

fn row_bg_from_hover_style(style: Style) -> Option<Style> {
    style.bg.map(|bg| Style {
        bg: Some(bg),
        ..Style::default()
    })
}

fn is_split_wrap_padding_line(vline: &DocumentVisualLine) -> bool {
    matches!(
        vline.kind,
        VisualLineKind::Text {
            continuation: true,
            ref spans,
            ..
        } if spans.is_empty()
    )
}

fn split_wrap_padding_row_bg_style(
    vline: &DocumentVisualLine,
    padding_style: Option<Style>,
) -> Option<Style> {
    if !is_split_wrap_padding_line(vline) {
        return None;
    }
    let style = padding_style?;
    style_paints_bg(style).then_some(Style {
        bg: style.bg,
        ..Style::default()
    })
}

fn paint_custom_gutter_row(
    buf: &mut Buffer,
    area: crate::render::layout::Rect,
    spans: &[crate::style::Span],
    inset: u16,
) {
    let area = area.intersection(buf.area());
    if area.is_empty() {
        return;
    }
    let mut painter = LineSpanPainter::new(buf, area, 0, 0);
    if inset > 0 {
        let inset_style = spans
            .iter()
            .find(|span| !span.content.is_empty())
            .or_else(|| spans.first())
            .map(|span| span.style)
            .unwrap_or_default();
        let cell_style = to_cell_style(inset_style);
        emit_repeated_spaces(inset as usize, |spaces| {
            painter.paint(spaces, cell_style);
        });
    }
    for s in spans {
        painter.paint(s.content.as_ref(), to_cell_style(s.style));
    }
}

fn paint_blank_custom_gutter_row(
    buf: &mut Buffer,
    area: crate::render::layout::Rect,
    spans: &[crate::style::Span],
    gutter_width: u16,
    inset: u16,
    override_style: Option<Style>,
) {
    let area = area.intersection(buf.area());
    if area.is_empty() {
        return;
    }
    let mut painter = LineSpanPainter::new(buf, area, 0, 0);
    let mut painted_width = 0usize;
    let fill_style = override_style.unwrap_or_else(|| {
        spans
            .iter()
            .rev()
            .find(|span| !span.content.is_empty())
            .or_else(|| spans.first())
            .map(|span| span.style)
            .unwrap_or_default()
    });

    if inset > 0 {
        let inset_style = override_style.unwrap_or_else(|| {
            spans
                .iter()
                .find(|span| !span.content.is_empty())
                .or_else(|| spans.first())
                .map(|span| span.style)
                .unwrap_or(fill_style)
        });
        let cell_style = to_cell_style(inset_style);
        emit_repeated_spaces(inset as usize, |spaces| {
            painter.paint(spaces, cell_style);
        });
        painted_width = painted_width.saturating_add(inset as usize);
    }

    for span in spans {
        let span_width = UnicodeWidthStr::width(span.content.as_ref());
        if span_width == 0 {
            continue;
        }
        let span_style = to_cell_style(override_style.unwrap_or(span.style));
        emit_repeated_spaces(span_width, |spaces| {
            painter.paint(spaces, span_style);
        });
        painted_width = painted_width.saturating_add(span_width);
    }

    let remaining = (gutter_width as usize).saturating_sub(painted_width);
    if remaining > 0 {
        let cell_style = to_cell_style(fill_style);
        emit_repeated_spaces(remaining, |spaces| {
            painter.paint(spaces, cell_style);
        });
    }
}

fn write_built_in_line_number_gutter_text(
    out: &mut String,
    source_num: usize,
    gutter_base: u16,
    gutter_gap: u16,
    show_separator: bool,
    line_number_content_gap: u16,
) {
    out.clear();
    let separator_cols = if show_separator { 2 } else { 0 };
    let digits = gutter_base
        .saturating_sub(separator_cols)
        .saturating_sub(line_number_content_gap);
    emit_repeated_spaces(gutter_gap as usize, |spaces| out.push_str(spaces));
    let _ = write!(out, "{:>width$}", source_num, width = digits as usize);
    if show_separator {
        out.push_str(" │");
    }
    emit_repeated_spaces(line_number_content_gap as usize, |spaces| {
        out.push_str(spaces)
    });
}

#[cfg(test)]
fn built_in_line_number_gutter_text(
    source_num: usize,
    gutter_base: u16,
    gutter_gap: u16,
    show_separator: bool,
    line_number_content_gap: u16,
) -> String {
    let mut out = String::new();
    write_built_in_line_number_gutter_text(
        &mut out,
        source_num,
        gutter_base,
        gutter_gap,
        show_separator,
        line_number_content_gap,
    );
    out
}

fn built_in_line_number_style(content_style: Style, line_number_style: Style) -> Style {
    Style {
        fg: content_style.fg,
        dim: Some(true),
        ..Style::default()
    }
    .patch(line_number_style)
}

/// Stream styled segments of a visual line without per-row allocations.
fn visit_line_segments(
    vline: &DocumentVisualLine,
    base_style: Style,
    doc_styles: &crate::widgets::document_view::DocumentStyles,
    rule_width: usize,
    border_scratch: &mut String,
    mut emit: impl FnMut(&str, Style),
) {
    match &vline.kind {
        VisualLineKind::Text {
            spans, indent_cols, ..
        } => {
            if *indent_cols > 0 {
                emit_repeated_spaces(*indent_cols as usize, |s| emit(s, base_style));
            }
            for span in spans {
                emit(span.content.as_ref(), base_style.patch(span.style));
            }
        }
        VisualLineKind::TableRow {
            cells,
            alignments,
            widths,
            border_variant,
            outer_frame,
            column_separators,
            cell_padding,
            ..
        } => {
            let border_style = base_style.patch(doc_styles.table_border_style);
            let glyphs = table_border_glyphs(*border_variant);
            if *outer_frame {
                emit(glyphs.left, border_style);
            }
            for (i, (cell, &col_w)) in cells.iter().zip(widths.iter()).enumerate() {
                let align = alignments.get(i).copied().unwrap_or(ColumnAlign::Left);
                if *cell_padding > 0 {
                    emit_repeated_spaces(*cell_padding as usize, |s| emit(s, base_style));
                }
                let content_col_w = col_w.saturating_sub(cell_padding.saturating_mul(2)) as usize;
                let content_w = span_width(cell) as usize;
                let pad = content_col_w.saturating_sub(content_w);
                let (lpad, rpad) = match align {
                    ColumnAlign::Left => (0, pad),
                    ColumnAlign::Right => (pad, 0),
                    ColumnAlign::Center => (pad / 2, pad - pad / 2),
                };
                if lpad > 0 {
                    emit_repeated_spaces(lpad, |s| emit(s, base_style));
                }
                for span in cell {
                    emit(span.content.as_ref(), base_style.patch(span.style));
                }
                if rpad > 0 {
                    emit_repeated_spaces(rpad, |s| emit(s, base_style));
                }
                if *cell_padding > 0 {
                    emit_repeated_spaces(*cell_padding as usize, |s| emit(s, base_style));
                }
                let has_next = i + 1 < widths.len();
                if has_next && *column_separators {
                    emit(glyphs.center, border_style);
                }
            }
            if *outer_frame {
                emit(glyphs.right, border_style);
            }
        }
        VisualLineKind::TableBorder {
            kind,
            widths,
            border_variant,
            outer_frame,
            column_separators,
        } => {
            let border_style = base_style.patch(doc_styles.table_border_style);
            let glyphs = table_border_glyphs(*border_variant);
            let kind = match kind {
                TableBorderKind::Top => TableBorderLineKind::Top,
                TableBorderKind::Mid => TableBorderLineKind::Mid,
                TableBorderKind::Bottom => TableBorderLineKind::Bottom,
            };
            write_table_border_line(
                border_scratch,
                kind,
                widths,
                glyphs,
                *outer_frame,
                *column_separators,
            );
            emit(border_scratch.as_str(), border_style);
        }
        VisualLineKind::HorizontalRule => {
            let style = base_style.patch(doc_styles.hr_style);
            emit_repeated_rules(rule_width.max(1), |s| emit(s, style));
        }
        VisualLineKind::ImageRow { .. } => {}
        VisualLineKind::SourceBlockRow { spans, .. } => {
            for span in spans {
                emit(span.content.as_ref(), base_style.patch(span.style));
            }
        }
        VisualLineKind::CodeLine {
            spans,
            number,
            block_style,
            indent_cols,
            left_inset,
            rect_width,
        } => {
            let effective = base_style.patch(*block_style);
            if *indent_cols > 0 {
                emit_repeated_spaces(*indent_cols as usize, |s| emit(s, base_style));
            }
            let blank = usize::from(*left_inset)
                .saturating_sub(number.as_ref().map_or(0, |n| n.content.len()));
            if blank > 0 {
                emit_repeated_spaces(blank, |s| emit(s, effective));
            }
            if let Some(number) = number {
                emit(number.content.as_ref(), effective.patch(number.style));
            }
            for span in spans {
                emit(span.content.as_ref(), effective.patch(span.style));
            }
            if style_paints_bg(effective) {
                let used_cols = left_inset.saturating_add(span_width(spans));
                let trailing = rect_width.saturating_sub(used_cols);
                if trailing > 0 {
                    emit_repeated_spaces(trailing as usize, |s| emit(s, effective));
                }
            }
        }
        VisualLineKind::CodeBlockChrome {
            kind,
            block_style,
            indent_cols,
            left_inset,
            rect_width,
        } => {
            let effective = base_style.patch(*block_style);
            if *indent_cols > 0 {
                emit_repeated_spaces(*indent_cols as usize, |s| emit(s, base_style));
            }
            match kind {
                crate::widgets::document_view::node::CodeBlockChromeKind::TopHalfBlock
                | crate::widgets::document_view::node::CodeBlockChromeKind::BottomHalfBlock => {
                    let block_paints_bg = style_paints_bg(*block_style)
                        || (block_style.bg_transform.is_some() && style_paints_bg(effective));
                    if *rect_width > 0 && block_paints_bg && style_paints_bg(effective) {
                        let half_style = Style {
                            fg: effective.bg,
                            bg: base_style.bg,
                            fg_transform: effective.bg_transform,
                            bg_transform: base_style.bg_transform,
                            ..Style::default()
                        };
                        match kind {
                            crate::widgets::document_view::node::CodeBlockChromeKind::TopHalfBlock => {
                                emit_repeated_top_halves(*rect_width as usize, |s| {
                                    emit(s, half_style);
                                });
                            }
                            _ => {
                                emit_repeated_bottom_halves(*rect_width as usize, |s| {
                                    emit(s, half_style);
                                });
                            }
                        }
                    }
                }
                crate::widgets::document_view::node::CodeBlockChromeKind::BlankPadding => {
                    if *rect_width > 0 && style_paints_bg(effective) {
                        emit_repeated_spaces(*rect_width as usize, |s| emit(s, effective));
                    }
                }
                crate::widgets::document_view::node::CodeBlockChromeKind::Header {
                    spans, ..
                } => {
                    let header_base = effective.patch(doc_styles.code_block_header_style);
                    if *left_inset > 0 {
                        emit_repeated_spaces(*left_inset as usize, |s| emit(s, effective));
                    }
                    for span in spans {
                        emit(span.content.as_ref(), header_base.patch(span.style));
                    }
                    if style_paints_bg(effective) {
                        let used_cols = left_inset.saturating_add(span_width(spans));
                        let trailing = rect_width.saturating_sub(used_cols);
                        if trailing > 0 {
                            emit_repeated_spaces(trailing as usize, |s| emit(s, effective));
                        }
                    }
                }
            }
        }
        VisualLineKind::BlockQuoteLine { spans, depth, .. } => {
            let bar_style = base_style.patch(doc_styles.blockquote_bar_style);
            for _ in 0..*depth {
                emit("│ ", bar_style);
            }
            for span in spans {
                emit(span.content.as_ref(), base_style.patch(span.style));
            }
        }
    }
}

fn fill_table_row_local_text_byte_ranges(
    cell_line_texts: &[std::sync::Arc<str>],
    widths: &[u16],
    alignments: &[ColumnAlign],
    cell_padding: u16,
    outer_frame: bool,
    column_separators: bool,
    out: &mut Vec<Option<(usize, usize)>>,
) {
    out.clear();
    out.reserve(widths.len());
    let mut cursor = 0usize;

    if outer_frame {
        cursor = cursor.saturating_add('│'.len_utf8());
    }

    for (i, &w) in widths.iter().enumerate() {
        cursor = cursor.saturating_add(cell_padding as usize);

        let content_col_w = (w as usize).saturating_sub(cell_padding.saturating_mul(2) as usize);
        let text = cell_line_texts.get(i).map(|s| s.as_ref()).unwrap_or("");
        let text_w = unicode_width::UnicodeWidthStr::width(text);
        let pad = content_col_w.saturating_sub(text_w);
        let align = alignments.get(i).copied().unwrap_or(ColumnAlign::Left);
        let (lpad, rpad) = match align {
            ColumnAlign::Left => (0, pad),
            ColumnAlign::Right => (pad, 0),
            ColumnAlign::Center => (pad / 2, pad - pad / 2),
        };

        cursor = cursor.saturating_add(lpad);
        let start = cursor;
        cursor = cursor.saturating_add(text.len());
        let end = cursor;
        cursor = cursor.saturating_add(rpad);

        cursor = cursor.saturating_add(cell_padding as usize);

        if i + 1 < widths.len() && column_separators {
            cursor = cursor.saturating_add('│'.len_utf8());
        }

        if start < end {
            out.push(Some((start, end)));
        } else {
            out.push(None);
        }
    }

    if outer_frame {
        cursor = cursor.saturating_add('│'.len_utf8());
    }
    let _ = cursor;
}

fn fill_table_selection_ranges_for_line(
    vline: &DocumentVisualLine,
    line_start: usize,
    selection: &DocumentTableRectSelection,
    locals: &mut Vec<Option<(usize, usize)>>,
    ranges: &mut Vec<(usize, usize)>,
) {
    ranges.clear();
    let VisualLineKind::TableRow {
        table_id,
        row_index,
        row_line_index,
        cell_line_texts,
        alignments,
        widths,
        outer_frame,
        column_separators,
        cell_padding,
        ..
    } = &vline.kind
    else {
        return;
    };

    if *table_id != selection.table_id
        || *row_index < selection.row_start
        || *row_index > selection.row_end
    {
        return;
    }

    fill_table_row_local_text_byte_ranges(
        cell_line_texts,
        widths,
        alignments,
        *cell_padding,
        *outer_frame,
        *column_separators,
        locals,
    );
    let cursor_cell_use_suffix = selection.cursor_col_index < selection.anchor_col_index;

    for col in selection.col_start..=selection.col_end {
        if let Some(Some((start, end))) = locals.get(col) {
            let base_start = *start;
            let mut local_start = base_start;
            let mut local_end = *end;

            if *row_index == selection.cursor_row_index && col == selection.cursor_col_index {
                if *row_line_index > selection.cursor_row_line_index {
                    continue;
                }
                if *row_line_index == selection.cursor_row_line_index
                    && selection.cursor_cell_line_anchor_byte != usize::MAX
                {
                    let text_len = cell_line_texts
                        .get(col)
                        .map(|s| s.len())
                        .unwrap_or(0)
                        .min(selection.cursor_cell_line_anchor_byte);
                    if cursor_cell_use_suffix {
                        local_start = base_start.saturating_add(text_len);
                    } else {
                        local_end = base_start.saturating_add(text_len);
                    }
                    if local_end < local_start {
                        local_end = local_start;
                    }
                }
            }

            if selection.anchor_row_index == selection.cursor_row_index
                && selection.anchor_col_index == selection.cursor_col_index
                && *row_index == selection.anchor_row_index
                && col == selection.anchor_col_index
                && *row_line_index == selection.anchor_row_line_index
                && selection.anchor_row_line_index == selection.cursor_row_line_index
            {
                let cell_len = cell_line_texts.get(col).map(|s| s.len()).unwrap_or(0);
                if selection.anchor_cell_line_anchor_byte == usize::MAX
                    && selection.cursor_cell_line_anchor_byte == usize::MAX
                {
                    local_start = base_start;
                    local_end = base_start.saturating_add(cell_len);
                } else {
                    let a = selection.anchor_cell_line_anchor_byte.min(cell_len);
                    let b = selection.cursor_cell_line_anchor_byte.min(cell_len);
                    let (a, b) = if a <= b { (a, b) } else { (b, a) };
                    local_start = base_start.saturating_add(a);
                    local_end = base_start.saturating_add(b);
                }
            }

            ranges.push((
                line_start.saturating_add(local_start),
                line_start.saturating_add(local_end),
            ));
        }
    }
}

#[cfg(test)]
fn table_selection_ranges_for_line(
    vline: &DocumentVisualLine,
    line_start: usize,
    selection: &DocumentTableRectSelection,
) -> Vec<(usize, usize)> {
    let mut locals = Vec::new();
    let mut ranges = Vec::new();
    fill_table_selection_ranges_for_line(vline, line_start, selection, &mut locals, &mut ranges);
    ranges
}

struct LineSelection<'a> {
    prefix_remaining: usize,
    cursor: usize,
    end: usize,
    ranges: &'a [(usize, usize)],
    style: Style,
    cuts: &'a mut Vec<usize>,
    whole_row: bool,
}

impl LineSelection<'_> {
    fn paint(&mut self, text: &str, style: Style, painter: &mut LineSpanPainter<'_>) {
        if self.ranges.is_empty() {
            painter.paint(text, to_cell_style(style));
            return;
        }
        // A selected diagram maps every visual row to the same source range.
        // Its source byte offsets cannot be used to slice the rendered glyphs.
        if self.whole_row {
            painter.paint(text, to_cell_style(style.patch(self.style)));
            return;
        }
        let offset = self.prefix_remaining.min(text.len());
        if offset != 0 {
            painter.paint(&text[..offset], to_cell_style(style));
            self.prefix_remaining -= offset;
        }
        let text = &text[offset..];
        if text.is_empty() {
            return;
        }
        let seg_start = self.cursor;
        let take = text.floor_char_boundary(self.end.saturating_sub(seg_start));
        let (seg_text, trailing) = text.split_at(take);
        let seg_end = seg_start + take;
        self.cursor = seg_end;
        let selection_ranges = self.ranges;
        let selection_style = self.style;
        let cuts = &mut self.cuts;
        let mut any_overlap = false;
        let mut fully_selected = false;
        for &(sel_start, sel_end) in selection_ranges {
            if sel_end <= seg_start || sel_start >= seg_end {
                continue;
            }
            any_overlap = true;
            if sel_start <= seg_start && sel_end >= seg_end {
                fully_selected = true;
                break;
            }
        }

        if !any_overlap {
            painter.paint(seg_text, to_cell_style(style));
        } else if fully_selected {
            painter.paint(seg_text, to_cell_style(style.patch(selection_style)));
        } else {
            cuts.clear();
            cuts.push(0);
            cuts.push(seg_text.len());
            for &(sel_start, sel_end) in selection_ranges {
                if sel_end <= seg_start || sel_start >= seg_end {
                    continue;
                }
                let raw_a = sel_start.saturating_sub(seg_start).min(seg_text.len());
                let raw_b = sel_end.saturating_sub(seg_start).min(seg_text.len());
                cuts.push(snap_cut_to_char_boundary(seg_text, raw_a));
                cuts.push(snap_cut_to_char_boundary(seg_text, raw_b));
            }
            cuts.sort_unstable();
            cuts.dedup();

            let unselected_cell = to_cell_style(style);
            let selected_cell = to_cell_style(style.patch(selection_style));
            for win in cuts.windows(2) {
                let a = win[0];
                let b = win[1];
                if a >= b {
                    continue;
                }
                let global_a = seg_start.saturating_add(a);
                let selected = selection_ranges
                    .iter()
                    .any(|(s, e)| global_a >= *s && global_a < *e);
                painter.paint(
                    &seg_text[a..b],
                    if selected {
                        selected_cell
                    } else {
                        unselected_cell
                    },
                );
            }
        }

        if !trailing.is_empty() {
            painter.paint(trailing, to_cell_style(style));
        }
    }
}

/// Snap a byte offset to the nearest char boundary (rounding down) to avoid
/// panics when slicing strings with stale selection offsets.
fn snap_cut_to_char_boundary(s: &str, idx: usize) -> usize {
    s.floor_char_boundary(idx)
}

#[cfg(test)]
mod tests {
    use super::{
        LineSelection, LineSpanPainter, built_in_line_number_gutter_text,
        built_in_line_number_style, full_row_bg_style_for_line, is_source_mode_continuation,
        paint_blank_custom_gutter_row, paint_custom_gutter_row, render_single_line_spans,
        table_selection_ranges_for_line, visit_line_segments,
    };
    use crate::render::common::to_cell_style;
    use crate::render::{buffer::Buffer, layout::Rect};
    use crate::style::{Color, Style};
    use crate::widgets::ColumnAlign;
    use crate::widgets::DocumentStyles;
    use crate::widgets::document_view::node::{
        DocumentTableRectSelection, DocumentVisualLine, VisualLineKind,
    };
    use std::sync::Arc;

    fn paint_selected(
        line: &DocumentVisualLine,
        style: Style,
        length: usize,
        end: usize,
        skip: usize,
    ) -> Buffer {
        let area = Rect::new(0, 0, 20, 1);
        let mut buffer = Buffer::empty(area);
        let mut painter = LineSpanPainter::new(&mut buffer, area, skip, 0);
        let mut selection = LineSelection {
            prefix_remaining: super::visual_line_render_prefix_bytes(line),
            cursor: 0,
            end: length,
            ranges: &[(0, end)],
            style: Style::new().bg(Color::Blue),
            cuts: &mut Vec::new(),
            whole_row: matches!(line.kind, VisualLineKind::SourceBlockRow { .. }),
        };
        visit_line_segments(
            line,
            style,
            &DocumentStyles::default(),
            20,
            &mut String::new(),
            |text, span_style| selection.paint(text, span_style, &mut painter),
        );
        buffer
    }

    fn selected_text(buffer: &Buffer) -> String {
        (0..buffer.area().width)
            .filter_map(|x| {
                let cell = &buffer[(x, 0)];
                (cell.bg == crate::render::style::Color::Blue).then_some(cell.symbol())
            })
            .collect()
    }

    #[test]
    fn selection_from_document_start_skips_render_only_prefix_chrome() {
        let line = DocumentVisualLine {
            source_line: 0,
            kind: VisualLineKind::BlockQuoteLine {
                spans: vec![
                    crate::style::Span::new("Mark"),
                    crate::style::Span::new("down"),
                ],
                depth: 1,
                links: vec![],
                wrap_gap: None,
            },
        };
        let row = paint_selected(&line, Style::default(), 8, 4, 0);
        assert_eq!(row[(0, 0)].symbol(), "│");
        assert_eq!(selected_text(&row), "Mark");
    }

    #[test]
    fn selecting_diagram_uses_source_range_without_slicing_box_glyphs() {
        let source = "flowchart TD\nA[Load accounts]";
        let border = " ┌───────────────┐";
        assert!(!border.is_char_boundary(source.len()));
        let line = DocumentVisualLine {
            source_line: 0,
            kind: VisualLineKind::SourceBlockRow {
                spans: vec![crate::style::Span::new(border)],
                source_text: Some(Arc::from(source)),
            },
        };
        let row = paint_selected(&line, Style::default(), source.len(), source.len(), 0);
        assert_eq!(selected_text(&row), border);
    }

    #[test]
    fn render_single_line_spans_skips_zero_width_style_anchors() {
        let area = crate::render::layout::Rect::new(0, 0, 4, 1);
        let mut buffer = crate::render::buffer::Buffer::empty(area);
        let spans = vec![
            crate::render::text::Span::raw(""),
            crate::render::text::Span::raw("abc"),
        ];

        render_single_line_spans(&mut buffer, area, &spans);

        let rendered = (0..3).map(|x| buffer[(x, 0)].symbol()).collect::<String>();
        assert_eq!(rendered, "abc");
    }

    #[test]
    fn full_row_background_uses_hidden_anchor_even_when_scrolled_past_text() {
        let line_bg = Style::new().bg(Color::Green);
        let line = DocumentVisualLine {
            source_line: 0,
            kind: VisualLineKind::Text {
                spans: vec![
                    crate::style::Span::new("").style(line_bg),
                    crate::style::Span::new("let ").style(line_bg),
                    crate::style::Span::new("changed").style(Style::new().bg(Color::LightGreen)),
                ],
                indent_cols: 0,
                continuation: false,
                links: vec![],
                wrap_gap: None,
            },
        };
        let bg = full_row_bg_style_for_line(
            &line,
            Style::default(),
            &DocumentStyles::default(),
            20,
            &mut String::new(),
        );
        assert_eq!(bg, Some(line_bg));
        let row = paint_selected(&line, Style::default(), 11, 11, 11);
        assert_eq!(row[(0, 0)].symbol(), " ");
        assert!(selected_text(&row).is_empty());
    }

    #[test]
    fn gutter_inset_and_continuation_preserve_custom_style_and_overrides() {
        let style = Style::new().bg(Color::Green);
        let override_style = Style::new().fg(Color::DarkGray).bg(Color::Blue);
        let spans = vec![crate::style::Span::new("12 + ").style(style)];
        let area = Rect::new(0, 0, 7, 1);
        let mut buf = Buffer::empty(area);
        paint_custom_gutter_row(&mut buf, area, &spans, 2);
        let text: String = (0..7).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(text, "  12 + ");
        for x in 0..7 {
            assert_eq!(Some(buf[(x, 0)].bg), to_cell_style(style).bg);
        }

        for replacement in [None, Some(override_style)] {
            let mut buf = Buffer::empty(area);
            paint_blank_custom_gutter_row(&mut buf, area, &spans, 7, 2, replacement);
            for x in 0..7 {
                let cell = &buf[(x, 0)];
                assert_eq!(cell.symbol(), " ");
                assert_eq!(
                    Some(cell.bg),
                    to_cell_style(replacement.unwrap_or(style)).bg
                );
                if let Some(replacement) = replacement {
                    assert_eq!(Some(cell.fg), to_cell_style(replacement).fg);
                }
            }
        }
    }

    #[test]
    fn builtin_line_number_text_uses_separator_when_enabled() {
        let text = built_in_line_number_gutter_text(7, 3, 1, true, 0);
        assert_eq!(text, " 7 │");
    }

    #[test]
    fn builtin_line_number_text_omits_separator_when_disabled() {
        let text = built_in_line_number_gutter_text(7, 3, 1, false, 0);
        assert_eq!(text, "   7");
    }

    #[test]
    fn builtin_line_number_text_applies_content_gap_with_and_without_separator() {
        let with_separator = built_in_line_number_gutter_text(7, 5, 1, true, 2);
        let without_separator = built_in_line_number_gutter_text(7, 3, 1, false, 2);

        assert_eq!(with_separator, " 7 │  ");
        assert_eq!(without_separator, " 7  ");
    }

    #[test]
    fn source_mode_continuation_detects_same_source_line_across_kinds() {
        let lines = vec![
            DocumentVisualLine {
                kind: VisualLineKind::TableBorder {
                    kind: crate::widgets::document_view::node::TableBorderKind::Top,
                    widths: vec![3],
                    border_variant: crate::style::BorderStyle::Plain,
                    outer_frame: true,
                    column_separators: true,
                },
                source_line: 4,
            },
            DocumentVisualLine {
                kind: VisualLineKind::TableRow {
                    cells: vec![vec![crate::style::Span::new("x")]],
                    cell_line_texts: vec![Arc::from("x")],
                    full_cell_texts: vec![Arc::from("x")],
                    alignments: vec![ColumnAlign::Left],
                    widths: vec![3],
                    table_id: 0,
                    row_index: 0,
                    row_line_index: 0,
                    border_variant: crate::style::BorderStyle::Plain,
                    outer_frame: true,
                    column_separators: true,
                    cell_padding: 0,
                },
                source_line: 4,
            },
            DocumentVisualLine {
                kind: VisualLineKind::Text {
                    spans: vec![crate::style::Span::new("next")],
                    indent_cols: 0,
                    continuation: false,
                    links: Vec::new(),
                    wrap_gap: None,
                },
                source_line: 5,
            },
        ];

        assert!(!is_source_mode_continuation(&lines, 0, 0));
        assert!(is_source_mode_continuation(&lines, 1, 0));
        assert!(!is_source_mode_continuation(&lines, 2, 0));
        assert!(!is_source_mode_continuation(&lines, 1, 1));
    }

    #[test]
    fn builtin_line_number_style_defaults_to_dim_content_color() {
        let content = Style::new().fg(Color::Green);
        let style = built_in_line_number_style(content, Style::default());
        assert_eq!(style.fg, Some(crate::style::Paint::Solid(Color::Green)));
        assert_eq!(style.dim, Some(true));
    }

    #[test]
    fn builtin_line_number_style_allows_overrides() {
        let content = Style::new().fg(Color::Green);
        let override_style = Style::new().fg(Color::Yellow).not_bold();
        let style = built_in_line_number_style(content, override_style);
        assert_eq!(style.fg, Some(crate::style::Paint::Solid(Color::Yellow)));
        assert_eq!(style.dim, Some(true));
        assert_eq!(style.bold, Some(false));
    }

    #[test]
    fn reverse_table_selection_trims_cursor_cell_from_right_edge() {
        let vline = DocumentVisualLine {
            kind: VisualLineKind::TableRow {
                cells: Vec::new(),
                cell_line_texts: vec![Arc::from("alpha"), Arc::from("beta")],
                full_cell_texts: vec![Arc::from("alpha"), Arc::from("beta")],
                alignments: vec![ColumnAlign::Left, ColumnAlign::Left],
                widths: vec![5, 4],
                table_id: 7,
                row_index: 0,
                row_line_index: 0,
                border_variant: crate::style::BorderStyle::Plain,
                outer_frame: false,
                column_separators: true,
                cell_padding: 0,
            },
            source_line: 0,
        };
        let selection = DocumentTableRectSelection {
            table_id: 7,
            row_start: 0,
            row_end: 1,
            col_start: 0,
            col_end: 1,
            anchor_row_index: 1,
            anchor_col_index: 1,
            anchor_row_line_index: 0,
            anchor_cell_line_anchor_byte: 4,
            cursor_row_index: 0,
            cursor_col_index: 0,
            cursor_row_line_index: 0,
            cursor_cell_line_anchor_byte: 2,
            tsv_text: Arc::from("pha\tbeta\ngamma\tdelta"),
        };

        let ranges = table_selection_ranges_for_line(&vline, 0, &selection);

        assert_eq!(ranges, vec![(2, 5), (8, 12)]);
    }

    #[test]
    fn table_selection_suffix_mode_clamped_cursor_highlights_full_cell() {
        let vline = DocumentVisualLine {
            kind: VisualLineKind::TableRow {
                cells: Vec::new(),
                cell_line_texts: vec![Arc::from("alpha"), Arc::from("beta")],
                full_cell_texts: vec![Arc::from("alpha"), Arc::from("beta")],
                alignments: vec![ColumnAlign::Left, ColumnAlign::Left],
                widths: vec![5, 4],
                table_id: 7,
                row_index: 0,
                row_line_index: 0,
                border_variant: crate::style::BorderStyle::Plain,
                outer_frame: false,
                column_separators: true,
                cell_padding: 0,
            },
            source_line: 0,
        };
        let selection = DocumentTableRectSelection {
            table_id: 7,
            row_start: 0,
            row_end: 1,
            col_start: 0,
            col_end: 1,
            anchor_row_index: 1,
            anchor_col_index: 1,
            anchor_row_line_index: 0,
            anchor_cell_line_anchor_byte: 4,
            cursor_row_index: 0,
            cursor_col_index: 0,
            cursor_row_line_index: 0,
            cursor_cell_line_anchor_byte: usize::MAX,
            tsv_text: Arc::from("alpha\tbeta\ngamma\tdelta"),
        };

        let ranges = table_selection_ranges_for_line(&vline, 0, &selection);

        assert_eq!(ranges, vec![(0, 5), (8, 12)]);
    }

    #[test]
    fn table_selection_same_column_vertical_highlights_prefix_to_cursor() {
        let vline = DocumentVisualLine {
            kind: VisualLineKind::TableRow {
                cells: Vec::new(),
                cell_line_texts: vec![Arc::from("delta")],
                full_cell_texts: vec![Arc::from("delta")],
                alignments: vec![ColumnAlign::Left],
                widths: vec![5],
                table_id: 3,
                row_index: 0,
                row_line_index: 0,
                border_variant: crate::style::BorderStyle::Plain,
                outer_frame: false,
                column_separators: true,
                cell_padding: 0,
            },
            source_line: 0,
        };
        let selection = DocumentTableRectSelection {
            table_id: 3,
            row_start: 0,
            row_end: 1,
            col_start: 0,
            col_end: 0,
            anchor_row_index: 1,
            anchor_col_index: 0,
            anchor_row_line_index: 0,
            anchor_cell_line_anchor_byte: 5,
            cursor_row_index: 0,
            cursor_col_index: 0,
            cursor_row_line_index: 0,
            cursor_cell_line_anchor_byte: 2,
            tsv_text: Arc::from("de\nomega"),
        };

        let ranges = table_selection_ranges_for_line(&vline, 0, &selection);

        assert_eq!(ranges, vec![(0, 2)]);
    }

    #[test]
    fn code_line_segments_fill_rect_width_and_keep_trailing_padding_non_selectable() {
        use crate::widgets::document_view::node::CodeBlockChromeKind;

        let canvas_bg = Color::Rgb(0x10, 0x10, 0x10);
        let code_bg = Color::Rgb(0x20, 0x24, 0x2c);
        let base_style = Style::new().bg(canvas_bg);
        let block_style = Style::new().bg(code_bg);
        let code_line = DocumentVisualLine {
            kind: VisualLineKind::CodeLine {
                number: None,
                spans: vec![crate::style::Span::new("hi")],
                block_style,
                indent_cols: 2,
                left_inset: 1,
                rect_width: 8,
            },
            source_line: 0,
        };
        let painted = paint_selected(&code_line, base_style, 2, 2, 0);
        assert_eq!(selected_text(&painted), "hi");
        for x in [0, 1] {
            assert_eq!(Some(painted[(x, 0)].bg), to_cell_style(base_style).bg);
        }
        for x in [2, 5, 6, 7, 8, 9] {
            assert_eq!(Some(painted[(x, 0)].bg), to_cell_style(block_style).bg);
        }

        // TopHalfBlock paints ▄ in code_bg over canvas_bg and is never selectable.
        let top = DocumentVisualLine {
            kind: VisualLineKind::CodeBlockChrome {
                kind: CodeBlockChromeKind::TopHalfBlock,
                block_style,
                indent_cols: 2,
                left_inset: 1,
                rect_width: 8,
            },
            source_line: 0,
        };
        let painted = paint_selected(&top, base_style, 0, 10, 0);
        assert!(selected_text(&painted).is_empty());
        for x in 2..10 {
            let cell = &painted[(x, 0)];
            assert_eq!(cell.symbol(), "▄");
            assert_eq!(Some(cell.fg), to_cell_style(block_style).bg);
            assert_eq!(Some(cell.bg), to_cell_style(base_style).bg);
        }

        // Scrolled past "hi", only trailing fill remains and none of it is selected.
        let short = DocumentVisualLine {
            kind: VisualLineKind::CodeLine {
                number: None,
                spans: vec![crate::style::Span::new("hi")],
                block_style,
                indent_cols: 0,
                left_inset: 1,
                rect_width: 8,
            },
            source_line: 0,
        };
        let painted = paint_selected(&short, base_style, 2, 10, 3);
        assert!(selected_text(&painted).is_empty());
        for x in 0..5 {
            assert_eq!(Some(painted[(x, 0)].bg), to_cell_style(block_style).bg);
        }
        assert_ne!(Some(painted[(5, 0)].bg), to_cell_style(block_style).bg);
    }

    #[test]
    fn source_line_numbers_skip_code_block_chrome_rows() {
        use crate::widgets::document_view::node::CodeBlockChromeKind;

        let chrome = |kind| DocumentVisualLine {
            kind: VisualLineKind::CodeBlockChrome {
                kind,
                block_style: Style::default(),
                indent_cols: 0,
                left_inset: 1,
                rect_width: 8,
            },
            source_line: 3,
        };
        let code = |source_line| DocumentVisualLine {
            kind: VisualLineKind::CodeLine {
                number: None,
                spans: vec![crate::style::Span::new("x")],
                block_style: Style::default(),
                indent_cols: 0,
                left_inset: 1,
                rect_width: 8,
            },
            source_line,
        };
        let lines = vec![
            chrome(CodeBlockChromeKind::TopHalfBlock),
            chrome(CodeBlockChromeKind::Header {
                spans: Vec::new(),
                hint: None,
            }),
            code(3),
            code(4),
            DocumentVisualLine {
                source_line: 4,
                ..chrome(CodeBlockChromeKind::BottomHalfBlock)
            },
        ];

        let numbered: Vec<bool> = (0..lines.len())
            .map(|vi| !is_source_mode_continuation(&lines, vi, 0))
            .collect();
        assert_eq!(numbered, vec![false, false, true, true, false]);
    }

    #[test]
    fn streaming_renderer_preserves_selection_h_scroll_clip_and_empty_line_highlight() {
        use super::{DocumentViewRenderCtx, render_document_view};
        use crate::render::Frame;
        use crate::render::buffer::Buffer;
        use crate::style::{Rect, Theme};
        use crate::widgets::DocumentView;
        use crate::widgets::document_view::node::DocumentViewNode;
        use crate::widgets::document_view::planner::{
            apply_visual_plan_to_node, build_document_visual_plan,
        };
        use crate::widgets::document_view::{ContentFormatter, FormatInput, PlainFormatter};

        let dv = DocumentView::new("abcdef\n\nghi")
            .border(false)
            .wrap(false)
            .scrollbar(false)
            .line_numbers(true)
            .selection_style(Style::new().bg(Color::Blue));
        let mut node = DocumentViewNode::from(dv);
        let doc = PlainFormatter.format(FormatInput {
            value: &node.value,
            content_type: None,
            document_styles: Some(&node.doc_styles),
        });
        let plan = build_document_visual_plan(&node, &doc, 16, 0);
        apply_visual_plan_to_node(&mut node, plan);
        // Select from byte 2 ("cdef\n\ngh") across the empty middle line.
        node.selection_anchor = Some(2);
        node.selection_cursor = 10;
        node.h_scroll_offset = 1;

        let rect = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 3,
        };
        let mut buf = Buffer::empty(crate::render::layout::Rect::new(0, 0, 12, 3));
        let mut frame = Frame::new(&mut buf);
        let theme = Theme::default();
        render_document_view(
            &mut frame,
            &node,
            DocumentViewRenderCtx {
                #[cfg(feature = "image")]
                images: None,
                rect,
                clip_bounds: Some(Rect {
                    x: 0,
                    y: 0,
                    w: 9,
                    h: 3,
                }),
                is_focused: false,
                is_hovered: false,
                scrollbar_focus_override: false,
                parent_integrated_v: None,
                parent_integrated_h: None,
                theme: &theme,
                copy_feedback_style: None,
                #[cfg(feature = "diff-view")]
                hover_mouse_pos: None,
                content_override: None,
            },
        );

        let gutter_w = node.gutter_width();
        let gutter_row0: String = (0..gutter_w).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(gutter_row0, "1 │");
        let content_row0: String = (gutter_w..9).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(content_row0, "bcdef ");
        // Byte 1 ('b') is unselected, byte 2 ('c') is selected.
        assert_ne!(buf[(gutter_w, 0)].bg, crate::render::style::Color::Blue);
        assert_eq!(buf[(gutter_w + 1, 0)].bg, crate::render::style::Color::Blue);
        // Empty middle line shows the synthetic selected newline cell.
        assert_eq!(buf[(gutter_w, 1)].symbol(), " ");
        assert_eq!(buf[(gutter_w, 1)].bg, crate::render::style::Color::Blue);
        // Clipped columns beyond x=9 remain untouched spaces.
        assert_eq!(buf[(9, 0)].symbol(), " ");
    }
}
