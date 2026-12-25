use std::sync::Arc;

use crate::render::primitives::{Block, Borders};

use crate::render::common::{
    apply_effect_style_clipped, border_horizontal_char, border_tabs_title_line,
    calculate_visible_borders, clear_fg_preserve_bg_clipped, fill_rect_clipped_style, skip_cells,
    style_paints_bg, style_uses_backdrop_bg, to_cell_style_with_terminal_bg,
};
use crate::style::{Color, Rect, RichText, Style};
use crate::widgets::GridProps;
use crate::widgets::TabVariant;
use crate::widgets::internal::StackProps;

pub(crate) struct VStackRenderCtx<'a> {
    pub active_tab_style: &'a Style,
    pub inactive_tab_style: &'a Style,
    pub tab_variant: &'a TabVariant,
    pub title_prefix: &'a Option<Arc<str>>,
    pub clip_rect: Option<Rect>,
    pub terminal_bg: Option<Color>,
}

pub(crate) fn render_vstack(
    f: &mut crate::render::Frame<'_>,
    props: &StackProps,
    tab_titles: &[RichText],
    active_tab: usize,
    rect: Rect,
    rrect: crate::render::layout::Rect,
    ctx: VStackRenderCtx<'_>,
) {
    let VStackRenderCtx {
        active_tab_style,
        inactive_tab_style,
        tab_variant,
        title_prefix,
        clip_rect,
        terminal_bg,
    } = ctx;
    let needs_bg = style_paints_bg(props.style);
    if needs_bg || props.border {
        if style_uses_backdrop_bg(props.style) {
            clear_fg_preserve_bg_clipped(f, rect, clip_rect);
        } else if needs_bg {
            fill_rect_clipped_style(f, rect, props.style, clip_rect, terminal_bg);
        }

        if props.border {
            let borders = calculate_visible_borders(rect, clip_rect);
            let mut block = Block::default()
                .borders(borders, props.border_style)
                .style(to_cell_style_with_terminal_bg(props.style, terminal_bg));

            if !tab_titles.is_empty() {
                let active_tab_style = props.style.patch(*active_tab_style);
                let inactive_tab_style = props.style.patch(*inactive_tab_style);
                let mut line = border_tabs_title_line(
                    tab_titles,
                    active_tab,
                    active_tab_style,
                    inactive_tab_style,
                    *tab_variant,
                    props.style,
                    props.style,
                );

                if let Some(prefix) = title_prefix {
                    use crate::render::text::Span;
                    let prefix_style =
                        to_cell_style_with_terminal_bg(active_tab_style, terminal_bg);
                    let prefix_span = Span::styled(prefix.to_string(), prefix_style);

                    let h_char = border_horizontal_char(props.border_style);
                    let sep_span = Span::styled(
                        h_char.to_string(),
                        to_cell_style_with_terminal_bg(props.style, terminal_bg),
                    );

                    line.spans.insert(0, sep_span);
                    line.spans.insert(0, prefix_span);
                }

                // A stack cut off on its left still draws each tab where a click finds it.
                let title_x = i32::from(rrect.x) + i32::from(borders.contains(Borders::LEFT));
                let hidden = title_x - (i32::from(rect.x) + 1);
                line.spans = skip_cells(line.spans, usize::try_from(hidden).unwrap_or(0));

                block = block.title(line);
            }
            f.render_widget(block, rrect);
        }
    }
}

pub(crate) struct GridRenderCtx {
    pub clip_rect: Option<Rect>,
    pub terminal_bg: Option<Color>,
}

pub(crate) fn render_grid(
    f: &mut crate::render::Frame<'_>,
    props: &GridProps,
    rect: Rect,
    rrect: crate::render::layout::Rect,
    ctx: GridRenderCtx,
) {
    let GridRenderCtx {
        clip_rect,
        terminal_bg,
    } = ctx;
    let needs_bg = style_paints_bg(props.style);
    if needs_bg || props.border {
        if style_uses_backdrop_bg(props.style) {
            clear_fg_preserve_bg_clipped(f, rect, clip_rect);
        } else if needs_bg {
            fill_rect_clipped_style(f, rect, props.style, clip_rect, terminal_bg);
        }

        if props.border {
            let borders = calculate_visible_borders(rect, clip_rect);
            let block = Block::default()
                .borders(borders, props.border_style)
                .style(to_cell_style_with_terminal_bg(props.style, terminal_bg));
            f.render_widget(block, rrect);
        }
    }
}

pub(crate) fn render_hstack(
    f: &mut crate::render::Frame<'_>,
    props: &StackProps,
    rect: Rect,
    rrect: crate::render::layout::Rect,
    clip_rect: Option<Rect>,
    terminal_bg: Option<Color>,
) {
    let needs_bg = style_paints_bg(props.style);
    if needs_bg || props.border {
        if style_uses_backdrop_bg(props.style) {
            clear_fg_preserve_bg_clipped(f, rect, clip_rect);
        } else if needs_bg {
            fill_rect_clipped_style(f, rect, props.style, clip_rect, terminal_bg);
        }

        if props.border {
            let borders = calculate_visible_borders(rect, clip_rect);
            let block = Block::default()
                .borders(borders, props.border_style)
                .style(to_cell_style_with_terminal_bg(props.style, terminal_bg));
            f.render_widget(block, rrect);
        }
    }
}

pub(crate) fn render_zstack_center(
    f: &mut crate::render::Frame<'_>,
    style: &Style,
    rect: Rect,
    _rrect: crate::render::layout::Rect,
    clip_rect: Option<Rect>,
    terminal_bg: Option<crate::render::style::Color>,
) {
    if style_uses_backdrop_bg(*style) {
        clear_fg_preserve_bg_clipped(f, rect, clip_rect);
    } else if style_paints_bg(*style) {
        fill_rect_clipped_style(
            f,
            rect,
            *style,
            clip_rect,
            terminal_bg.map(crate::render::common::from_cell_color),
        );
    }

    apply_effect_style_clipped(f, rect, *style, clip_rect, terminal_bg);
}
