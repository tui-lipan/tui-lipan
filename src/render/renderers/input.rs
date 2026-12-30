use std::borrow::Cow;

use crate::render::primitives::{Block, Clear, Paragraph};
use crate::render::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::core::node::NodeId;
use crate::render::common::{
    CursorPlacement, calculate_visible_borders, clear_fg_preserve_bg_clipped, finalize_style,
    resolve_interactive_style_raw, style_backdrop, style_paints_bg, style_uses_backdrop_bg,
    to_buffer_rect, to_cell_style, truncate_end_with_ellipsis,
};
use crate::render::renderers::theme::{
    with_theme_error, with_theme_input_focus, with_theme_muted, with_theme_primary,
};
use crate::render::tree::{RenderState, apply_copy_feedback_to_selection_style};
use crate::style::{BorderStyle, Rect, Style, ThemeRole, resolve_slot};
use crate::utils::text as util;
use crate::widgets::internal::InputGeometry;

pub(crate) struct InputRenderCtx<'a> {
    pub placeholder: Option<&'a str>,
    pub prefix: Option<&'a str>,
    pub prefix_style: Style,
    pub focus_prefix_style: Style,
    pub suffix: Option<&'a str>,
    pub suffix_style: Style,
    pub focus_suffix_style: Style,
    pub truncate_head: bool,
    pub style: Style,
    pub focus_content_style: Style,
    pub placeholder_style: Style,
    pub focus_placeholder_style: Style,
    pub selection_style: Style,
    pub border_style: BorderStyle,
    pub hover_border_style: Option<BorderStyle>,
    pub mask: Option<char>,
    pub is_focused: bool,
    pub show_selection: bool,
    pub show_static_caret: bool,
    pub is_hovered: bool,
    pub blink_visible: bool,
    pub disabled: bool,
    pub read_only: bool,
    pub caret: CursorPlacement<'a>,
    pub rrect: crate::render::layout::Rect,
    pub clip_rect: Option<Rect>,
    pub error: Option<&'a str>,
    pub error_style: Style,
    pub geometry: InputGeometry,
}

pub(crate) fn render_input(
    f: &mut crate::render::Frame<'_>,
    value: &str,
    cursor: usize,
    anchor: Option<usize>,
    ctx: InputRenderCtx<'_>,
) {
    let InputRenderCtx {
        placeholder,
        prefix,
        prefix_style,
        focus_prefix_style,
        suffix,
        suffix_style,
        focus_suffix_style,
        truncate_head,
        style,
        focus_content_style,
        placeholder_style,
        focus_placeholder_style,
        selection_style,
        border_style,
        hover_border_style,
        mask,
        is_focused,
        show_selection,
        show_static_caret,
        is_hovered,
        blink_visible,
        disabled,
        read_only,
        caret,
        rrect,
        clip_rect,
        error,
        error_style,
        geometry,
    } = ctx;
    let mut chrome_style = style;
    let content_style = if is_focused {
        focus_content_style
    } else {
        style
    };
    let ph_style = if is_focused {
        focus_placeholder_style
    } else {
        placeholder_style
    };
    let pre_style = if is_focused {
        focus_prefix_style
    } else {
        prefix_style
    };
    let suf_style = if is_focused {
        focus_suffix_style
    } else {
        suffix_style
    };

    if !disabled
        && error.is_some()
        && let Some(error_fg) = error_style.fg
    {
        chrome_style = chrome_style.patch(Style::new().fg(error_fg));
    }

    let InputGeometry {
        field,
        draws_border,
        content: inner,
        error_row,
    } = geometry;
    let field_rrect = to_buffer_rect(field).intersection(rrect);
    if draws_border {
        let block_style = chrome_style;
        let mut border_type = border_style;
        if !disabled
            && is_hovered
            && let Some(bt) = hover_border_style
        {
            border_type = bt;
        }

        let borders = calculate_visible_borders(field, clip_rect);
        let block = Block::default()
            .borders(borders, border_type)
            .style(to_cell_style(block_style));

        if style_uses_backdrop_bg(block_style) {
            clear_fg_preserve_bg_clipped(f, field, clip_rect);
        } else if style_paints_bg(block_style) {
            f.render_widget(Clear, field_rrect);
        }
        f.render_widget(block, field_rrect);
    } else if style_uses_backdrop_bg(chrome_style) {
        clear_fg_preserve_bg_clipped(f, field, clip_rect);
    } else if style_paints_bg(chrome_style) {
        f.render_widget(Clear, field_rrect);
        let bg = Block::default().style(to_cell_style(chrome_style));
        f.render_widget(bg, field_rrect);
    }

    if let (Some(err), Some(error_row)) = (error, error_row) {
        let error_rrect = to_buffer_rect(error_row).intersection(rrect);
        if !error_rrect.is_empty() {
            let err_line = Line::from(Span::styled(
                truncate_end_with_ellipsis(err, error_rrect.width),
                to_cell_style(error_style),
            ));
            f.render_widget(Paragraph::new(err_line), error_rrect);
        }
    }

    if inner.is_empty() {
        return;
    }

    let inner_rrect = to_buffer_rect(inner);
    let effective_rrect = inner_rrect.intersection(rrect);

    // Calculate scroll offset to account for clipping
    let dx = (effective_rrect.x as i32)
        .saturating_sub(inner.x as i32)
        .max(0) as u16;
    let dy = (effective_rrect.y as i32)
        .saturating_sub(inner.y as i32)
        .max(0) as u16;

    let prefix = prefix.unwrap_or("");
    let suffix = suffix.unwrap_or("");
    let prefix_w = UnicodeWidthStr::width(prefix) as u16;
    let suffix_w = UnicodeWidthStr::width(suffix) as u16;
    let content_w = inner.w.saturating_sub(prefix_w.saturating_add(suffix_w));

    if content_w == 0 {
        let mut spans = Vec::new();
        if !prefix.is_empty() {
            spans.push(Span::styled(prefix, to_cell_style(pre_style)));
        }
        if !suffix.is_empty() {
            spans.push(Span::styled(suffix, to_cell_style(suf_style)));
        }
        let line = Line::from(spans);
        let p = Paragraph::new(line).scroll((dy, dx));
        f.render_widget(p, effective_rrect);
        return;
    }

    let view = util::InputViewport::new(
        value,
        cursor,
        anchor,
        content_w,
        is_focused,
        truncate_head,
        mask,
    );
    if view.line.is_empty() {
        let mut spans = Vec::new();
        if !prefix.is_empty() {
            spans.push(Span::styled(prefix, to_cell_style(pre_style)));
        }

        if let Some(ph) = placeholder {
            let ph_line = ph.lines().next().unwrap_or("");
            let content = if content_w <= 2 {
                Cow::Borrowed(&ph_line[..util::end_at_width(ph_line, 0, content_w.into())])
            } else {
                truncate_end_with_ellipsis(ph_line, content_w)
            };
            spans.push(Span::styled(content.to_string(), to_cell_style(ph_style)));
            // Pad to content_w to keep suffix at a consistent position
            let pad = content_w.saturating_sub(UnicodeWidthStr::width(content.as_ref()) as u16);
            if pad > 0 {
                spans.push(Span::styled(
                    " ".repeat(pad as usize),
                    to_cell_style(content_style),
                ));
            }
        } else {
            // Pad to content_w to keep suffix at a consistent position
            if content_w > 0 {
                spans.push(Span::styled(
                    " ".repeat(content_w as usize),
                    to_cell_style(content_style),
                ));
            }
        }

        if !suffix.is_empty() {
            spans.push(Span::styled(suffix, to_cell_style(suf_style)));
        }

        let p = Paragraph::new(Line::from(spans)).scroll((dy, dx));
        f.render_widget(p, effective_rrect);
    } else {
        let mut spans = Vec::new();
        if !prefix.is_empty() {
            spans.push(Span::styled(prefix, to_cell_style(pre_style)));
        }
        if view.left_ellipsis {
            spans.push(Span::styled("…", to_cell_style(content_style)));
        }
        let visible = view.visible.clone();
        let mut push = |range: std::ops::Range<usize>, style| {
            if !range.is_empty() {
                spans.push(Span::styled(
                    view.line[range].to_owned(),
                    to_cell_style(style),
                ));
            }
        };
        if let Some(selection) = &view.selection
            && !disabled
            && show_selection
        {
            let start = selection.start.clamp(visible.start, visible.end);
            let end = selection.end.clamp(visible.start, visible.end);
            push(visible.start..start, content_style);
            push(start..end, selection_style);
            push(end..visible.end, content_style);
        } else {
            push(visible.clone(), content_style);
        }
        if view.right_ellipsis {
            spans.push(Span::styled("…", to_cell_style(content_style)));
        }
        let content_width = UnicodeWidthStr::width(&view.line[visible]) as u16
            + u16::from(view.left_ellipsis)
            + u16::from(view.right_ellipsis);
        let pad = content_w.saturating_sub(content_width);
        if pad > 0 {
            spans.push(Span::styled(
                " ".repeat(pad as usize),
                to_cell_style(content_style),
            ));
        }

        if !suffix.is_empty() {
            spans.push(Span::styled(suffix, to_cell_style(suf_style)));
        }

        let p = Paragraph::new(Line::from(spans)).scroll((dy, dx));
        f.render_widget(p, effective_rrect);
    }

    // Render cursor (only if no selection or at selection edge)
    if (is_focused || show_static_caret) && !disabled && !read_only {
        let cx = inner
            .x
            .saturating_add(prefix_w as i16)
            .saturating_add(view.cursor_x as i16);
        let cy = inner.y;

        // Only show cursor if there's no selection (or blink is visible)
        let has_selection = view.selection.is_some();

        if blink_visible
            && !has_selection
            && cx >= effective_rrect.x as i16
            && cx < (effective_rrect.x as i32 + effective_rrect.width as i32) as i16
            && cy >= effective_rrect.y as i16
            && cy < (effective_rrect.y as i32 + effective_rrect.height as i32) as i16
        {
            let position = crate::render::layout::Position::new(cx.max(0) as u16, cy.max(0) as u16);
            caret.place(f, position);
            crate::render::tree::preedit::text_line(
                position,
                effective_rrect.x.saturating_add(effective_rrect.width),
            );
        }
    }
}

pub(crate) fn render_input_node(
    state: &mut RenderState<'_, '_, '_>,
    node_id: NodeId,
    node: &crate::widgets::internal::InputNode,
    rect: Rect,
    rrect: crate::render::layout::Rect,
    clip_bounds: Option<Rect>,
) {
    let is_focused = Some(node_id) == state.ctx.focused && !node.disabled;
    let is_hovered = Some(node_id) == state.ctx.hovered && !node.disabled;
    let contrast_policy = state.ctx.contrast_policy;
    let theme = state.ctx.tree.node(node_id).active_theme();
    let focus_style = resolve_slot(theme, ThemeRole::Focus, &node.focus_style);
    let hover_style = resolve_slot(theme, ThemeRole::Hover, &node.hover_style);
    let selection_style = apply_copy_feedback_to_selection_style(
        state.ctx,
        node_id,
        resolve_slot(theme, ThemeRole::TextSelection, &node.selection_style),
    );
    let style = with_theme_primary(theme, node.style);
    let disabled_style = with_theme_muted(theme, node.disabled_style);
    let base_style = finalize_style(
        resolve_interactive_style_raw(
            style,
            focus_style,
            hover_style,
            disabled_style,
            is_focused,
            is_hovered,
            node.disabled,
        ),
        None,
        contrast_policy,
    );
    let (effective_cursor, effective_anchor) = node.selection(
        state
            .ctx
            .read_only_selection
            .and_then(|selections| selections.get(&node_id)),
    );

    render_input(
        state.f,
        &node.value,
        effective_cursor,
        effective_anchor,
        InputRenderCtx {
            placeholder: node.placeholder.as_deref(),
            prefix: node.prefix.as_deref(),
            prefix_style: finalize_style(
                base_style.patch(with_theme_muted(theme, node.prefix_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            focus_prefix_style: finalize_style(
                base_style.patch(with_theme_primary(theme, node.focus_prefix_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            suffix: node.suffix.as_deref(),
            suffix_style: finalize_style(
                base_style.patch(with_theme_muted(theme, node.suffix_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            focus_suffix_style: finalize_style(
                base_style.patch(with_theme_primary(theme, node.focus_suffix_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            truncate_head: node.truncate_head,
            style: base_style,
            focus_content_style: finalize_style(
                base_style.patch(with_theme_input_focus(theme, node.focus_content_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            placeholder_style: finalize_style(
                base_style.patch(with_theme_muted(theme, node.placeholder_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            focus_placeholder_style: finalize_style(
                base_style.patch(with_theme_muted(theme, node.focus_placeholder_style)),
                style_backdrop(base_style),
                contrast_policy,
            ),
            selection_style: finalize_style(
                base_style.patch(selection_style),
                style_backdrop(base_style),
                contrast_policy,
            ),
            border_style: node.border_style,
            hover_border_style: node.hover_border_style,
            mask: node.mask,
            is_focused,
            show_selection: (is_focused && !node.truncate_head) || node.selected_without_focus,
            show_static_caret: !is_focused && state.ctx.static_caret_node == Some(node_id),
            is_hovered,
            blink_visible: (!is_focused && state.ctx.static_caret_node == Some(node_id))
                || crate::app::caret::caret_is_lit(
                    state.ctx.tree,
                    node_id,
                    state.ctx.blink_visible,
                ),
            disabled: node.disabled,
            read_only: node.read_only,
            caret: CursorPlacement::tracked(state.ctx.cursor_position, state.ctx.tree, node_id),
            rrect,
            clip_rect: clip_bounds,
            error: node.error.as_deref(),
            error_style: finalize_style(
                with_theme_error(theme, node.error_style),
                None,
                contrast_policy,
            ),
            geometry: node.geometry(rect),
        },
    );
}

#[cfg(test)]
mod tests {
    use crate::backend::terminal::Terminal;
    use crate::backend::terminal::TestBackend;
    use crate::render::style::Modifier;

    use super::{CursorPlacement, InputGeometry, InputRenderCtx, render_input};
    use crate::style::{BorderStyle, Padding, Rect, Style};

    fn test_input_ctx<'a>(
        rect: Rect,
        focus_content_style: Style,
        border: bool,
        is_focused: bool,
        placeholder: Option<&'a str>,
        error: Option<&'a str>,
        reserve_error_row: bool,
    ) -> InputRenderCtx<'a> {
        InputRenderCtx {
            placeholder,
            prefix: None,
            prefix_style: Style::default(),
            focus_prefix_style: Style::default(),
            suffix: None,
            suffix_style: Style::default(),
            focus_suffix_style: Style::default(),
            truncate_head: false,
            style: Style::default(),
            focus_content_style,
            placeholder_style: Style::default(),
            focus_placeholder_style: Style::default(),
            selection_style: Style::default(),
            border_style: BorderStyle::Plain,
            hover_border_style: None,
            mask: None,
            is_focused,
            show_selection: is_focused,
            show_static_caret: false,
            is_hovered: false,
            blink_visible: true,
            disabled: false,
            read_only: false,
            caret: CursorPlacement::untracked(),
            rrect: crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
            clip_rect: None,
            error,
            error_style: Style::default(),
            geometry: InputGeometry::new(
                rect,
                border,
                Padding::default(),
                reserve_error_row || error.is_some(),
            ),
        }
    }

    #[test]
    fn focus_style_does_not_bold_input_content() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 1,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::fixed(
            backend,
            crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
        );

        terminal
            .draw(|f| {
                render_input(
                    f,
                    "hello",
                    0,
                    None,
                    test_input_ctx(rect, Style::default(), false, true, None, None, false),
                );
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        assert!(!buffer[(0, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn bordered_focus_does_not_auto_bold_input_chrome() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 3,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::fixed(
            backend,
            crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
        );

        terminal
            .draw(|f| {
                render_input(
                    f,
                    "hello",
                    0,
                    None,
                    test_input_ctx(
                        rect,
                        Style::new().fg(crate::style::Color::Cyan),
                        true,
                        true,
                        None,
                        None,
                        false,
                    ),
                );
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        assert!(!buffer[(0, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn focus_content_style_can_bold_input_content_explicitly() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 1,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::fixed(
            backend,
            crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
        );

        terminal
            .draw(|f| {
                render_input(
                    f,
                    "hello",
                    0,
                    None,
                    test_input_ctx(rect, Style::new().bold(), false, true, None, None, false),
                );
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        assert!(buffer[(0, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn bordered_input_reserves_error_row_below_border() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 4,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::fixed(
            backend,
            crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
        );

        terminal
            .draw(|f| {
                render_input(
                    f,
                    "hi",
                    0,
                    None,
                    test_input_ctx(
                        rect,
                        Style::default(),
                        true,
                        false,
                        None,
                        Some("required"),
                        false,
                    ),
                );
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 2)].symbol(), "└");
        assert_eq!(buffer[(11, 2)].symbol(), "┘");

        let error_row = (0..rect.w)
            .map(|x| buffer[(x, 3)].symbol())
            .collect::<String>();
        assert!(error_row.starts_with("required"));
    }

    #[test]
    fn reserved_error_row_keeps_layout_stable_without_message() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 4,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::fixed(
            backend,
            crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
        );

        terminal
            .draw(|f| {
                render_input(
                    f,
                    "hi",
                    0,
                    None,
                    test_input_ctx(rect, Style::default(), true, false, None, None, true),
                );
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 2)].symbol(), "└");
        assert_eq!(buffer[(11, 2)].symbol(), "┘");
        let bottom_row = (0..rect.w)
            .map(|x| buffer[(x, 3)].symbol())
            .collect::<String>();
        assert!(bottom_row.trim().is_empty());
    }

    #[test]
    fn empty_unfocused_input_still_renders_error_text() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 18,
            h: 4,
        };
        let backend = TestBackend::new(rect.w, rect.h);
        let mut terminal = Terminal::fixed(
            backend,
            crate::render::layout::Rect::new(0, 0, rect.w, rect.h),
        );

        terminal
            .draw(|f| {
                render_input(
                    f,
                    "",
                    0,
                    None,
                    test_input_ctx(
                        rect,
                        Style::default(),
                        true,
                        false,
                        Some("placeholder"),
                        Some("required"),
                        true,
                    ),
                );
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        let error_row = (0..rect.w)
            .map(|x| buffer[(x, 3)].symbol())
            .collect::<String>();
        assert!(error_row.starts_with("required"));
    }
}
