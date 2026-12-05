use ratatui::text::{Line, Span, Text as RText};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::ContrastPolicy;
use crate::backend::ratatui_backend::common::{
    apply_label_effect, calculate_visible_borders, finalize_style, snapshot_buffer_rect,
    style_backdrop, style_paints_bg, to_ratatui_border_set, to_ratatui_border_type,
    to_ratatui_rect, to_ratatui_style, truncate_end_with_ellipsis,
};
use crate::backend::ratatui_backend::render::RenderState;
use crate::backend::ratatui_backend::renderers::theme::{
    with_theme_accent, with_theme_muted, with_theme_primary, with_theme_role,
};
use crate::core::node::NodeId;
use crate::style::resolve::{Durability, StateLayer, resolve_state_cascade};
use crate::style::{BorderStyle, FileIconPalette, Padding, Rect, Style, ThemeRole, resolve_slot};
use crate::utils::file_icons::FileIconOverride;
use crate::widgets::draggable_tab_bar::{
    DraggableTabHitTarget, OverflowControlSide, OverflowLabels, TabLabelClocks, TabViewportLayout,
    VisibleTab,
};
use crate::widgets::label::{LabelPosition, LabelSpec, LabelWindow};
use crate::widgets::{
    DraggableTab, DraggableTabBar, DraggableTabBarOverflow, DraggableTabBarVariant,
    DraggableTabHitPart, DraggableTabKind, FileIconStyle, LabelPresentation, caps_fit_padding,
};
use std::collections::HashMap;

fn resolve_draggable_base_style(
    style: Style,
    focus_style: Style,
    hover_style: Style,
    disabled_style: Style,
    is_focused: bool,
    is_hovered: bool,
    disabled: bool,
) -> Style {
    if disabled {
        return resolve_state_cascade(
            style,
            &[StateLayer {
                style: &disabled_style,
                durability: Durability::Durable,
            }],
        );
    }

    let mut layers = Vec::with_capacity(2);
    if is_hovered {
        layers.push(StateLayer {
            style: &hover_style,
            durability: Durability::Transient,
        });
    }
    if is_focused {
        layers.push(StateLayer {
            style: &focus_style,
            durability: Durability::Durable,
        });
    }
    resolve_state_cascade(style, &layers)
}

struct DraggableTabStyleCtx {
    tab_style: Style,
    bar_tab_hover_style: Style,
    tab_hover_style: Style,
    bar_active_style: Style,
    tab_active_style: Style,
    disabled_style: Style,
    is_hovered: bool,
    is_active: bool,
    disabled: bool,
}

fn resolve_draggable_tab_style(base: Style, ctx: DraggableTabStyleCtx) -> Style {
    let DraggableTabStyleCtx {
        tab_style,
        bar_tab_hover_style,
        tab_hover_style,
        bar_active_style,
        tab_active_style,
        disabled_style,
        is_hovered,
        is_active,
        disabled,
    } = ctx;
    let base = base.patch(tab_style);
    let mut layers = Vec::with_capacity(3);
    if is_active {
        layers.push(StateLayer {
            style: &bar_active_style,
            durability: Durability::Durable,
        });
        layers.push(StateLayer {
            style: &tab_active_style,
            durability: Durability::Durable,
        });
    } else if is_hovered && !disabled {
        layers.push(StateLayer {
            style: &bar_tab_hover_style,
            durability: Durability::Transient,
        });
        layers.push(StateLayer {
            style: &tab_hover_style,
            durability: Durability::Transient,
        });
    }
    if disabled {
        layers.push(StateLayer {
            style: &disabled_style,
            durability: Durability::Durable,
        });
    }
    resolve_state_cascade(base, &layers)
}

fn resolve_hover_control_style(
    base: Style,
    control_style: Style,
    hover_style: Style,
    disabled_style: Style,
    is_hovered: bool,
    disabled: bool,
) -> Style {
    let base = base.patch(control_style);
    let mut layers = Vec::with_capacity(2);
    if is_hovered && !disabled {
        layers.push(StateLayer {
            style: &hover_style,
            durability: Durability::Transient,
        });
    }
    if disabled {
        layers.push(StateLayer {
            style: &disabled_style,
            durability: Durability::Durable,
        });
    }
    resolve_state_cascade(base, &layers)
}

fn resolve_draggable_accent_style(
    tab_style: Style,
    bar_accent_style: Style,
    tab_accent_style: Style,
    disabled_style: Style,
    disabled: bool,
) -> Style {
    let mut accent = bar_accent_style.patch(tab_accent_style);
    if disabled {
        accent = accent.patch(disabled_style);
    }
    tab_style.patch(accent)
}

fn tab_cap_glyphs(
    caps: Option<(char, char)>,
    paint_caps: bool,
    tab_style: Style,
    base_style: Style,
) -> Option<(char, char)> {
    caps.filter(|caps| paint_caps && tab_style.bg != base_style.bg && caps_fit_padding(*caps))
}

fn cap_ratatui_style(tab_style: Style, base_style: Style) -> ratatui::style::Style {
    let mut cap_style = Style::new();
    cap_style.fg = tab_style.bg;
    cap_style.bg = base_style.bg;
    to_ratatui_style(cap_style)
}

fn push_pad_or_cap(
    spans: &mut Vec<Span<'_>>,
    cap: Option<char>,
    tab_rs: ratatui::style::Style,
    cap_rs: ratatui::style::Style,
) {
    if let Some(glyph) = cap {
        spans.push(Span::styled(glyph.to_string(), cap_rs));
    } else {
        spans.push(Span::styled(" ", tab_rs));
    }
}

fn tab_inner_rect(rect: Rect, borders: Borders, padding: Padding) -> Rect {
    rect.inset(Padding {
        left: u16::from(borders.contains(Borders::LEFT)),
        right: u16::from(borders.contains(Borders::RIGHT)),
        top: u16::from(borders.contains(Borders::TOP)),
        bottom: u16::from(borders.contains(Borders::BOTTOM)),
    })
    .inset(padding)
}

fn hovered_tab_target(
    inner: Rect,
    layout: &TabViewportLayout,
    mouse: Option<(u16, u16)>,
) -> Option<DraggableTabHitTarget> {
    let (x, y) = mouse?;
    let col = i32::from(x) - i32::from(inner.x);
    if i32::from(y) != i32::from(inner.y) || !(0..i32::from(inner.w)).contains(&col) {
        return None;
    }
    layout.hit_target(col as usize)
}

fn tab_label_budget(tab: &VisibleTab, close_hidden: bool) -> usize {
    // Lend the gap and symbol columns to the label while the close button is hidden.
    // The total width of the tab and the close hit region never move.
    let close_slot = match (close_hidden, tab.metrics.close_start, tab.metrics.close_end) {
        (true, Some(start), Some(end)) => 1 + end - start,
        _ => 0,
    };
    tab.metrics.label_width.saturating_add(close_slot)
}

fn tab_label_rect(
    inner: Rect,
    tab: &VisibleTab,
    budget: usize,
    accent: Option<char>,
    icon: Option<&crate::style::Span>,
) -> Rect {
    let icon_width = icon.map_or(0, |span| {
        1 + crate::utils::spans::display_width(&span.content)
    });
    let accent_width = accent.map_or(0, |ch| {
        let mut bytes = [0; 4];
        crate::utils::spans::display_width(ch.encode_utf8(&mut bytes))
    });
    let x = i32::from(inner.x) + tab.start as i32 - tab.clip_left as i32
        + (1 + icon_width + accent_width) as i32;
    Rect {
        x: x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        y: inner.y,
        w: budget.min(u16::MAX as usize) as u16,
        h: 1,
    }
}

pub(crate) struct DraggableTabBarRenderCtx<'a> {
    pub style: Style,
    pub focus_style: Style,
    pub hover_style: Style,
    pub tab_hover_style: Style,
    pub active_style: Style,
    pub close_style: Style,
    pub close_hover_style: Style,
    pub divider: char,
    pub caps: Option<(char, char)>,
    pub border: bool,
    pub border_style: BorderStyle,
    pub padding: Padding,
    pub variant: DraggableTabBarVariant,
    pub accent_symbol: char,
    pub active_accent_symbol: char,
    pub accent_style: Style,
    pub active_accent_style: Style,
    pub close_symbol: &'a str,
    pub show_close_buttons: bool,
    pub close_on_hover_only: bool,
    pub label_clocks: &'a TabLabelClocks,
    pub label_presentation: &'a LabelPresentation,
    pub tab_max_width: Option<u16>,
    pub overflow: DraggableTabBarOverflow,
    pub scroll_offset: usize,
    pub show_overflow_controls: bool,
    pub overflow_style: Style,
    pub overflow_hover_style: Style,
    pub overflow_labels: &'a OverflowLabels,
    pub empty_text: Option<&'a str>,
    pub empty_text_style: Style,
    pub show_file_icons: bool,
    pub file_icon_style: FileIconStyle,
    pub file_icon_palette: &'a FileIconPalette,
    pub file_icon_overrides: &'a HashMap<std::sync::Arc<str>, FileIconOverride>,
    pub width_lock: Option<crate::widgets::draggable_tab_bar::TabWidthLock>,
    pub is_focused: bool,
    pub is_hovered: bool,
    pub mouse_pos: Option<(u16, u16)>,
    pub disabled: bool,
    pub disabled_style: Style,
    pub contrast_policy: ContrastPolicy,
    pub clip_rect: Option<crate::style::Rect>,
    pub effect_phase: u64,
    pub terminal_bg: Option<ratatui::style::Color>,
}

pub(crate) fn render_draggable_tab_bar(
    f: &mut ratatui::Frame<'_>,
    tabs: &[DraggableTab],
    selected: Option<usize>,
    rect: crate::style::Rect,
    rrect: ratatui::layout::Rect,
    ctx: DraggableTabBarRenderCtx<'_>,
) {
    let DraggableTabBarRenderCtx {
        style,
        focus_style,
        hover_style,
        tab_hover_style,
        active_style,
        close_style,
        close_hover_style,
        divider,
        caps,
        border,
        border_style,
        padding,
        variant,
        accent_symbol,
        active_accent_symbol,
        accent_style,
        active_accent_style,
        close_symbol,
        show_close_buttons,
        close_on_hover_only,
        label_clocks,
        label_presentation,
        tab_max_width,
        overflow,
        scroll_offset,
        show_overflow_controls,
        overflow_style,
        overflow_hover_style,
        overflow_labels,
        empty_text,
        empty_text_style,
        show_file_icons,
        file_icon_style,
        file_icon_palette,
        file_icon_overrides,
        width_lock,
        is_focused,
        is_hovered,
        mouse_pos,
        disabled,
        disabled_style,
        contrast_policy,
        clip_rect,
        effect_phase,
        terminal_bg,
    } = ctx;
    let base_raw_style = resolve_draggable_base_style(
        style,
        focus_style,
        hover_style,
        disabled_style,
        is_focused,
        is_hovered,
        disabled,
    );
    let base_style = finalize_style(base_raw_style, None, contrast_policy);

    let borders = if border {
        calculate_visible_borders(rect, clip_rect)
    } else {
        Borders::empty()
    };

    if style_paints_bg(base_style) {
        f.render_widget(Clear, rrect);
    }

    if border {
        let mut block = Block::default()
            .borders(borders)
            .border_type(to_ratatui_border_type(border_style))
            .style(to_ratatui_style(base_style));

        if let Some(set) = to_ratatui_border_set(border_style) {
            block = block.border_set(set);
        }

        f.render_widget(block, rrect);
    } else if style_paints_bg(base_style) {
        let bg = Block::default().style(to_ratatui_style(base_style));
        f.render_widget(bg, rrect);
    }

    let inner = tab_inner_rect(rect, borders, padding);
    if inner.w == 0 || inner.h == 0 {
        return;
    }

    let inner_rrect_unclipped = to_ratatui_rect(inner);
    let inner_rrect = if let Some(clip) = clip_rect {
        let clip = to_ratatui_rect(clip);
        inner_rrect_unclipped.intersection(clip)
    } else {
        inner_rrect_unclipped
    };

    if inner_rrect.width == 0 || inner_rrect.height == 0 {
        return;
    }

    let dy = (inner_rrect.y as i32).saturating_sub(inner.y as i32).max(0) as u16;
    // How many columns the bar has lost off its *left* edge, the horizontal twin of `dy`. A bar can
    // start left of the visible area either because it sits part-way outside its parent - a Canvas
    // child at a negative offset, which is how a panel slides in - or because a clip begins inside
    // it. `to_ratatui_rect` folds a negative origin away to zero, so without this the bar would be
    // re-anchored at the visible edge and re-laid-out into it rather than clipped, and a bar sliding
    // in would appear to grow its tabs out of nothing instead of arriving.
    let dx = (inner_rrect.x as i32).saturating_sub(inner.x as i32).max(0) as u16;

    let len = tabs.len();
    if len == 0 {
        if let Some(text) = empty_text {
            let style = finalize_style(
                base_style.patch(empty_text_style),
                style_backdrop(base_style),
                contrast_policy,
            );
            // Truncated against the bar's own width rather than the visible slice, so a clipped
            // bar shows the middle of its placeholder rather than a differently-ellipsised one.
            let content = truncate_end_with_ellipsis(text, inner.w);
            let paragraph =
                Paragraph::new(Span::styled(content.to_string(), to_ratatui_style(style)))
                    .scroll((dy, dx));
            f.render_widget(paragraph, inner_rrect);
        }
        return;
    }
    let selected = selected.map(|s| s.min(len.saturating_sub(1)));

    let disp_opts = crate::widgets::draggable_tab_bar::TabDisplayOptions {
        variant,
        divider,
        accent_symbol,
        close_symbol,
        show_close_buttons,
        tab_max_width,
        overflow,
        show_file_icons,
        file_icon_style,
        file_icon_palette,
        file_icon_overrides,
        width_lock,
    };
    let vp_opts = crate::widgets::draggable_tab_bar::TabViewportOptions {
        scroll_offset,
        viewport_width: inner.w as usize,
        show_overflow_controls,
        overflow_labels: overflow_labels.clone(),
    };
    let layout = DraggableTabBar::viewport_layout(tabs, &disp_opts, &vp_opts);

    let hovered_target = if !disabled && is_hovered {
        hovered_tab_target(inner, &layout, mouse_pos)
    } else {
        None
    };

    let hovered_tab = match hovered_target {
        Some(DraggableTabHitTarget::Tab(hit)) => Some(hit.index),
        _ => None,
    };
    let hovered_close_tab = match hovered_target {
        Some(DraggableTabHitTarget::Tab(hit)) if hit.part == DraggableTabHitPart::Close => {
            Some(hit.index)
        }
        _ => None,
    };
    let hovered_control = match hovered_target {
        Some(DraggableTabHitTarget::Overflow(side)) => Some(side),
        _ => None,
    };

    // A segment's rect on screen, and how much of it was trimmed off its left edge getting there.
    // Positions come from the bar's own origin, which can be negative, so a segment that starts
    // off-screen keeps its place instead of being pulled into view; the trim is handed back for the
    // caller to spend as horizontal scroll, which is what clips the segment's content to match.
    let segment_rect = |start: usize, width: usize| -> (ratatui::layout::Rect, u16) {
        let start = start.min(inner.w as usize);
        let width = width.min((inner.w as usize).saturating_sub(start));
        if width == 0 {
            return (
                ratatui::layout::Rect {
                    x: inner_rrect_unclipped.x,
                    y: inner_rrect_unclipped.y,
                    width: 0,
                    height: 0,
                },
                0,
            );
        }

        let origin = i32::from(inner.x).saturating_add(start as i32);
        let placed = crate::style::Rect {
            x: origin.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            y: inner.y,
            w: width as u16,
            h: inner.h,
        };
        let clipped = to_ratatui_rect(placed).intersection(inner_rrect);
        let trim = i32::from(clipped.x)
            .saturating_sub(origin)
            .clamp(0, i32::from(u16::MAX)) as u16;
        (clipped, trim)
    };

    let mut tab_spans = Vec::new();
    let mut label_effects = Vec::new();
    let mut tab_effects: Vec<(crate::style::Rect, &[crate::style::VisualEffect])> = Vec::new();
    let mut content_scroll = 0u16;
    if let Some(first) = layout.visible_tabs.first() {
        let first_view_start = first.start.saturating_sub(layout.content_start);
        let first_full_start = layout
            .offset
            .saturating_add(first_view_start)
            .saturating_sub(first.clip_left);
        let line_start = first_full_start.min(layout.offset);
        let mut cursor = line_start;

        for vis in &layout.visible_tabs {
            let view_start = vis.start.saturating_sub(layout.content_start);
            let full_start = layout
                .offset
                .saturating_add(view_start)
                .saturating_sub(vis.clip_left);

            if full_start > cursor {
                let gap = full_start.saturating_sub(cursor);
                if matches!(variant, DraggableTabBarVariant::Bordered) {
                    tab_spans.push(Span::styled(
                        divider.to_string(),
                        to_ratatui_style(base_style),
                    ));
                    if gap > 1 {
                        tab_spans.push(Span::styled(
                            " ".repeat(gap.saturating_sub(1)),
                            to_ratatui_style(base_style),
                        ));
                    }
                } else {
                    tab_spans.push(Span::styled(" ".repeat(gap), to_ratatui_style(base_style)));
                }
            }

            let tab = &tabs[vis.index];
            if !tab.effects.is_empty() {
                let origin_x = i32::from(inner.x)
                    .saturating_add(vis.start as i32)
                    .saturating_sub(vis.clip_left as i32)
                    .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                    as i16;
                let tab_rect = crate::style::Rect {
                    x: origin_x,
                    y: inner.y,
                    w: vis.metrics.width.min(u16::MAX as usize) as u16,
                    h: inner.h,
                };
                tab_effects.push((tab_rect, tab.effects.as_slice()));
            }
            let is_action_tab = tab.kind == DraggableTabKind::Action;
            let is_tab_hovered = hovered_tab == Some(vis.index);
            let is_close_hovered = hovered_close_tab == Some(vis.index);
            let is_active = !is_action_tab && selected == Some(vis.index);

            let has_close = vis.metrics.close_start.is_some();
            let close_symbol_hidden = has_close && close_on_hover_only && !is_tab_hovered;
            let label_budget = tab_label_budget(vis, close_symbol_hidden);
            let label_spans = [crate::style::Span::new(tab.label.clone())];
            let spec = LabelSpec::new(&label_spans, label_budget, label_presentation.overflow);
            let active =
                !disabled && !is_action_tab && label_presentation.marquee_active(is_tab_hovered);
            let label = if dy == 0 && label_presentation.tracks_animation() {
                label_clocks.window(&spec, label_presentation, vis.index, &tab.label, active)
            } else {
                spec.window(label_presentation, &LabelPosition::REST)
            };

            let tab_style = resolve_draggable_tab_style(
                base_raw_style,
                DraggableTabStyleCtx {
                    tab_style: tab.style,
                    bar_tab_hover_style: tab_hover_style,
                    tab_hover_style: tab.hover_style,
                    bar_active_style: active_style,
                    tab_active_style: tab.active_style,
                    disabled_style,
                    is_hovered: is_tab_hovered,
                    is_active,
                    disabled,
                },
            );
            let tab_style = finalize_style(tab_style, style_backdrop(base_style), contrast_policy);
            let tab_rs = to_ratatui_style(tab_style);
            let cap_rs = cap_ratatui_style(tab_style, base_style);
            let cap_glyphs = tab_cap_glyphs(
                caps,
                is_active || is_tab_hovered || tab.capped,
                tab_style,
                base_style,
            );
            let (left_cap, right_cap) = match cap_glyphs {
                Some((left, right)) => (Some(left), Some(right)),
                None => (None, None),
            };

            let icon = crate::widgets::draggable_tab_bar::resolve_tab_icon(
                tab,
                show_file_icons,
                file_icon_style,
                file_icon_palette,
                file_icon_overrides,
            );

            let accent_ch = if is_active {
                active_accent_symbol
            } else {
                accent_symbol
            };
            if let Some(effect) = label.overflow_effect(label_presentation) {
                let accent =
                    matches!(variant, DraggableTabBarVariant::FrameLine).then_some(accent_ch);
                label_effects.push(TabLabelEffect {
                    bounds: tab_label_rect(inner, vis, label_budget, accent, icon.as_ref()),
                    effect,
                    overflow: label.overflow,
                });
            }
            match variant {
                DraggableTabBarVariant::Bordered => {
                    push_pad_or_cap(&mut tab_spans, left_cap, tab_rs, cap_rs);

                    if let Some(icon) = &icon {
                        let icon_style = finalize_style(
                            tab_style.patch(icon.style),
                            style_backdrop(tab_style),
                            contrast_policy,
                        );
                        tab_spans.push(Span::styled(
                            icon.content.as_ref().to_string(),
                            to_ratatui_style(icon_style),
                        ));
                        tab_spans.push(Span::styled(" ", to_ratatui_style(tab_style)));
                    }

                    push_tab_label(&mut tab_spans, &label, tab_style, label_budget);

                    if let Some(badge) = &tab.right_badge {
                        tab_spans.push(Span::styled(" ", to_ratatui_style(tab_style)));
                        let badge_style = finalize_style(
                            tab_style.patch(badge.style),
                            style_backdrop(tab_style),
                            contrast_policy,
                        );
                        tab_spans.push(Span::styled(
                            badge.content.as_ref().to_string(),
                            to_ratatui_style(badge_style),
                        ));
                    }

                    if has_close && !close_symbol_hidden {
                        let close = resolve_hover_control_style(
                            tab_style,
                            close_style,
                            close_hover_style,
                            disabled_style,
                            is_close_hovered,
                            disabled,
                        );
                        let close =
                            finalize_style(close, style_backdrop(tab_style), contrast_policy);
                        tab_spans.push(Span::styled(" ", to_ratatui_style(tab_style)));
                        tab_spans.push(Span::styled(
                            close_symbol.to_string(),
                            to_ratatui_style(close),
                        ));
                    }

                    push_pad_or_cap(&mut tab_spans, right_cap, tab_rs, cap_rs);
                }
                DraggableTabBarVariant::FrameLine => {
                    let (accent_host, accent_backdrop) = if left_cap.is_some() {
                        (base_style, style_backdrop(base_style))
                    } else {
                        (tab_style, style_backdrop(tab_style))
                    };
                    let accent = if is_active {
                        resolve_draggable_accent_style(
                            accent_host,
                            active_accent_style,
                            tab.active_accent_style,
                            disabled_style,
                            disabled,
                        )
                    } else {
                        resolve_draggable_accent_style(
                            accent_host,
                            accent_style,
                            tab.accent_style,
                            disabled_style,
                            disabled,
                        )
                    };
                    let accent = finalize_style(accent, accent_backdrop, contrast_policy);
                    tab_spans.push(Span::styled(
                        accent_ch.to_string(),
                        to_ratatui_style(accent),
                    ));
                    push_pad_or_cap(&mut tab_spans, left_cap, tab_rs, cap_rs);

                    if let Some(icon) = &icon {
                        let icon_style = finalize_style(
                            tab_style.patch(icon.style),
                            style_backdrop(tab_style),
                            contrast_policy,
                        );
                        tab_spans.push(Span::styled(
                            icon.content.as_ref().to_string(),
                            to_ratatui_style(icon_style),
                        ));
                        tab_spans.push(Span::styled(" ", to_ratatui_style(tab_style)));
                    }

                    push_tab_label(&mut tab_spans, &label, tab_style, label_budget);

                    if let Some(badge) = &tab.right_badge {
                        tab_spans.push(Span::styled(" ", to_ratatui_style(tab_style)));
                        let badge_style = finalize_style(
                            tab_style.patch(badge.style),
                            style_backdrop(tab_style),
                            contrast_policy,
                        );
                        tab_spans.push(Span::styled(
                            badge.content.as_ref().to_string(),
                            to_ratatui_style(badge_style),
                        ));
                    }

                    if has_close && !close_symbol_hidden {
                        let close = resolve_hover_control_style(
                            tab_style,
                            close_style,
                            close_hover_style,
                            disabled_style,
                            is_close_hovered,
                            disabled,
                        );
                        let close =
                            finalize_style(close, style_backdrop(tab_style), contrast_policy);
                        tab_spans.push(Span::styled(" ", to_ratatui_style(tab_style)));
                        tab_spans.push(Span::styled(
                            close_symbol.to_string(),
                            to_ratatui_style(close),
                        ));
                    }

                    push_pad_or_cap(&mut tab_spans, right_cap, tab_rs, cap_rs);
                }
            }

            cursor = full_start.saturating_add(vis.metrics.width);
        }

        content_scroll = layout
            .offset
            .saturating_sub(line_start)
            .min(u16::MAX as usize) as u16;
    }

    let (content_rect, content_trim) = segment_rect(layout.content_start, layout.content_width);
    if content_rect.width > 0 && content_rect.height > 0 {
        let content_clip = crate::style::Rect {
            x: content_rect.x as i16,
            y: content_rect.y as i16,
            w: content_rect.width,
            h: content_rect.height,
        };
        let effect_clip = clip_rect.map_or(content_clip, |clip| content_clip.intersection(&clip));
        let p = Paragraph::new(RText::from(Line::from(tab_spans)))
            .scroll((dy, content_scroll.saturating_add(content_trim)));
        let backdrop = label_effects
            .iter()
            .any(|label| label.effect.uses_backdrop())
            .then(|| snapshot_buffer_rect(f, content_clip, Some(effect_clip)))
            .flatten();
        f.render_widget(p, content_rect);
        for (tab_rect, effects) in tab_effects {
            crate::backend::ratatui_backend::common::apply_visual_effects_clipped(
                f,
                tab_rect,
                effects,
                effect_phase,
                Some(effect_clip),
                terminal_bg,
            );
        }
        if dy == 0 {
            for label in label_effects {
                apply_label_effect(
                    f,
                    label.bounds,
                    label.effect,
                    effect_phase,
                    Some(effect_clip),
                    terminal_bg,
                    (backdrop.as_ref(), label.overflow),
                );
            }
        }
    }

    if let Some(left) = &layout.left_control {
        let s = resolve_hover_control_style(
            base_raw_style,
            overflow_style,
            overflow_hover_style,
            disabled_style,
            hovered_control == Some(OverflowControlSide::Left),
            disabled,
        );
        let s = finalize_style(s, style_backdrop(base_style), contrast_policy);
        let (rect, trim) = segment_rect(left.start, left.end.saturating_sub(left.start));
        if rect.width > 0 && rect.height > 0 {
            let p = Paragraph::new(RText::from(Line::from(vec![Span::styled(
                left.label.as_ref().to_string(),
                to_ratatui_style(s),
            )])))
            .scroll((dy, trim));
            f.render_widget(p, rect);
        }
    }

    if let Some(right) = &layout.right_control {
        let s = resolve_hover_control_style(
            base_raw_style,
            overflow_style,
            overflow_hover_style,
            disabled_style,
            hovered_control == Some(OverflowControlSide::Right),
            disabled,
        );
        let s = finalize_style(s, style_backdrop(base_style), contrast_policy);
        let (rect, trim) = segment_rect(right.start, right.end.saturating_sub(right.start));
        if rect.width > 0 && rect.height > 0 {
            let p = Paragraph::new(RText::from(Line::from(vec![Span::styled(
                right.label.as_ref().to_string(),
                to_ratatui_style(s),
            )])))
            .scroll((dy, trim));
            f.render_widget(p, rect);
        }
    }
}

struct TabLabelEffect<'a> {
    bounds: Rect,
    effect: &'a crate::style::VisualEffect,
    overflow: crate::style::LabelOverflow,
}

fn push_tab_label(line: &mut Vec<Span<'static>>, label: &LabelWindow, style: Style, budget: usize) {
    line.extend(label.spans.iter().map(|span| {
        Span::styled(
            span.content.as_ref().to_owned(),
            to_ratatui_style(style.patch(span.style)),
        )
    }));
    let padding = budget.saturating_sub(crate::utils::spans::spans_width(&label.spans));
    if padding > 0 {
        line.push(Span::styled(" ".repeat(padding), to_ratatui_style(style)));
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn for_each_overflowing_tab_label(
    node: &crate::widgets::internal::DraggableTabBarNode,
    theme: &crate::style::Theme,
    rect: Rect,
    clip: Rect,
    mouse: Option<(u16, u16)>,
    mut visit: impl FnMut(Rect, Rect),
) {
    let borders = if node.border {
        calculate_visible_borders(rect, Some(clip))
    } else {
        Borders::empty()
    };
    let inner = tab_inner_rect(rect, borders, node.padding);
    let visible = clip.intersection(&inner);
    if visible.is_empty() || visible.y != inner.y {
        return;
    }
    let (tabs, selected) = node.displayed_tabs();
    let selected = selected.map(|index| index.min(tabs.len().saturating_sub(1)));
    let mut display = node.display_options();
    if node.file_icon_palette == FileIconPalette::default() {
        display.file_icon_palette = &theme.file_icons;
    }
    let viewport = node.viewport_options(inner.w as usize);
    let layout = DraggableTabBar::viewport_layout(&tabs, &display, &viewport);
    let hovered = if !node.disabled {
        match hovered_tab_target(inner, &layout, mouse) {
            Some(DraggableTabHitTarget::Tab(hit)) => Some(hit.index),
            _ => None,
        }
    } else {
        None
    };
    let content = Rect {
        x: inner.x.saturating_add(layout.content_start as i16),
        y: inner.y,
        w: layout.content_width as u16,
        h: 1,
    }
    .intersection(&clip);
    for vis in &layout.visible_tabs {
        let tab = &tabs[vis.index];
        let budget = tab_label_budget(vis, node.close_on_hover_only && hovered != Some(vis.index));
        if budget == 0 || crate::utils::spans::display_width(&tab.label) <= budget {
            continue;
        }
        let accent = matches!(node.variant, DraggableTabBarVariant::FrameLine).then(|| {
            if tab.kind == DraggableTabKind::Tab && selected == Some(vis.index) {
                node.active_accent_symbol
            } else {
                node.accent_symbol
            }
        });
        let icon = crate::widgets::draggable_tab_bar::resolve_tab_icon(
            tab,
            display.show_file_icons,
            display.file_icon_style,
            display.file_icon_palette,
            display.file_icon_overrides,
        );
        visit(
            tab_label_rect(inner, vis, budget, accent, icon.as_ref()),
            content,
        );
    }
}

pub(crate) fn render_draggable_tab_bar_node(
    state: &mut RenderState<'_, '_, '_>,
    node_id: NodeId,
    node: &crate::widgets::internal::DraggableTabBarNode,
    rect: crate::style::Rect,
    rrect: ratatui::layout::Rect,
    clip_bounds: Option<crate::style::Rect>,
) {
    let is_focused = Some(node_id) == state.ctx.focused && !node.disabled;
    let is_hovered = Some(node_id) == state.ctx.hovered && !node.disabled;
    let contrast_policy = state.ctx.contrast_policy;
    let theme = state.ctx.tree.node(node_id).active_theme();
    let focus_style = resolve_slot(theme, ThemeRole::Focus, &node.focus_style);
    let hover_style = resolve_slot(theme, ThemeRole::Hover, &node.hover_style);
    let tab_hover_style = resolve_slot(theme, ThemeRole::ItemHover, &node.tab_hover_style);
    let active_style = resolve_slot(theme, ThemeRole::Selection, &node.active_style);
    let (mut tabs, selected) = node.displayed_tabs();
    for tab in &mut tabs {
        if let Some(spinner) = tab
            .leading
            .as_mut()
            .and_then(|leading| leading.spinner_mut())
        {
            spinner.spinner.style = with_theme_accent(theme, spinner.spinner.style);
        }
    }
    let file_icon_palette = if node.file_icon_palette == FileIconPalette::default() {
        &theme.file_icons
    } else {
        &node.file_icon_palette
    };
    render_draggable_tab_bar(
        state.f,
        &tabs,
        selected,
        rect,
        rrect,
        DraggableTabBarRenderCtx {
            style: with_theme_primary(theme, node.style),
            focus_style,
            hover_style,
            tab_hover_style,
            active_style,
            close_style: with_theme_muted(theme, node.close_style),
            close_hover_style: with_theme_role(theme, ThemeRole::Hover, node.close_hover_style),
            divider: node.divider,
            caps: node.caps,
            border: node.border,
            border_style: node.border_style,
            padding: node.padding,
            variant: node.variant,
            accent_symbol: node.accent_symbol,
            active_accent_symbol: node.active_accent_symbol,
            accent_style: with_theme_muted(theme, node.accent_style),
            active_accent_style: with_theme_accent(theme, node.active_accent_style),
            close_symbol: &node.close_symbol,
            show_close_buttons: node.show_close_buttons,
            close_on_hover_only: node.close_on_hover_only,
            label_clocks: &node.label_clocks,
            label_presentation: &node.label_presentation,
            tab_max_width: node.tab_max_width,
            overflow: node.overflow,
            scroll_offset: node.scroll_offset,
            show_overflow_controls: node.show_overflow_controls,
            overflow_style: with_theme_muted(theme, node.overflow_style),
            overflow_hover_style: with_theme_role(
                theme,
                ThemeRole::Hover,
                node.overflow_hover_style,
            ),
            overflow_labels: &node.overflow_labels,
            empty_text: node.empty_text.as_deref(),
            empty_text_style: with_theme_muted(theme, node.empty_text_style),
            show_file_icons: node.show_file_icons,
            file_icon_style: node.file_icon_style,
            file_icon_palette,
            file_icon_overrides: &node.file_icon_overrides,
            width_lock: node.width_lock,
            is_focused,
            is_hovered,
            mouse_pos: state.ctx.mouse_pos,
            disabled: node.disabled,
            disabled_style: with_theme_muted(theme, node.disabled_style),
            contrast_policy,
            clip_rect: clip_bounds,
            effect_phase: state.ctx.effect_phase,
            terminal_bg: state.ctx.terminal_bg,
        },
    );
}

#[cfg(test)]
mod tests {
    use crate::style::{Color, ColorTransform, Style};

    use super::{
        DraggableTabStyleCtx, resolve_draggable_accent_style, resolve_draggable_tab_style,
    };

    #[test]
    fn active_draggable_tab_suppresses_hover_transform() {
        let base = Style::new().bg(Color::rgb(10, 10, 10));
        let hover = Style::new()
            .bg(Color::Blue)
            .transform_bg(ColorTransform::dim(0.5));
        let active = Style::new().bg(Color::rgb(200, 180, 160));

        let resolved = resolve_draggable_tab_style(
            base,
            DraggableTabStyleCtx {
                tab_style: Style::new(),
                bar_tab_hover_style: hover,
                tab_hover_style: Style::new(),
                bar_active_style: active,
                tab_active_style: Style::new(),
                disabled_style: Style::new(),
                is_hovered: true,
                is_active: true,
                disabled: false,
            },
        )
        .resolve_color_transforms();

        assert_eq!(
            resolved.bg,
            Some(crate::style::Paint::Solid(Color::rgb(200, 180, 160)))
        );
    }

    #[test]
    fn hover_only_draggable_tab_uses_transient_hover_effect() {
        let base = Style::new().bg(Color::rgb(10, 10, 10));
        let hover = Style::new().transform_bg(ColorTransform::dim(0.5));

        let resolved = resolve_draggable_tab_style(
            base,
            DraggableTabStyleCtx {
                tab_style: Style::new(),
                bar_tab_hover_style: hover,
                tab_hover_style: Style::new(),
                bar_active_style: Style::new().bg(Color::Green),
                tab_active_style: Style::new(),
                disabled_style: Style::new(),
                is_hovered: true,
                is_active: false,
                disabled: false,
            },
        )
        .resolve_color_transforms();

        assert_eq!(
            resolved.bg,
            Some(crate::style::Paint::Solid(Color::rgb(5, 5, 5)))
        );
    }

    #[test]
    fn per_tab_active_style_patches_over_bar_active_style() {
        let resolved = resolve_draggable_tab_style(
            Style::new(),
            DraggableTabStyleCtx {
                tab_style: Style::new(),
                bar_tab_hover_style: Style::new(),
                tab_hover_style: Style::new(),
                bar_active_style: Style::new().fg(Color::Blue).bg(Color::Green),
                tab_active_style: Style::new().fg(Color::Red),
                disabled_style: Style::new(),
                is_hovered: false,
                is_active: true,
                disabled: false,
            },
        );

        assert_eq!(resolved.fg, Some(crate::style::Paint::Solid(Color::Red)));
        assert_eq!(resolved.bg, Some(crate::style::Paint::Solid(Color::Green)));
    }

    #[test]
    fn per_tab_hover_style_patches_over_bar_tab_hover_style() {
        let resolved = resolve_draggable_tab_style(
            Style::new(),
            DraggableTabStyleCtx {
                tab_style: Style::new(),
                bar_tab_hover_style: Style::new().fg(Color::Blue).bg(Color::Green),
                tab_hover_style: Style::new().fg(Color::Red),
                bar_active_style: Style::new(),
                tab_active_style: Style::new(),
                disabled_style: Style::new(),
                is_hovered: true,
                is_active: false,
                disabled: false,
            },
        );

        assert_eq!(resolved.fg, Some(crate::style::Paint::Solid(Color::Red)));
        assert_eq!(resolved.bg, Some(crate::style::Paint::Solid(Color::Green)));
    }

    #[test]
    fn disabled_style_overrides_per_tab_active_style() {
        let resolved = resolve_draggable_tab_style(
            Style::new(),
            DraggableTabStyleCtx {
                tab_style: Style::new(),
                bar_tab_hover_style: Style::new(),
                tab_hover_style: Style::new(),
                bar_active_style: Style::new().fg(Color::Blue),
                tab_active_style: Style::new().fg(Color::Red),
                disabled_style: Style::new().fg(Color::DarkGray),
                is_hovered: false,
                is_active: true,
                disabled: true,
            },
        );

        assert_eq!(
            resolved.fg,
            Some(crate::style::Paint::Solid(Color::DarkGray))
        );
    }

    #[test]
    fn per_tab_accent_style_patches_over_bar_accent_style() {
        let resolved = resolve_draggable_accent_style(
            Style::new().bg(Color::Black),
            Style::new().fg(Color::Blue).bold(),
            Style::new().fg(Color::Red),
            Style::new(),
            false,
        );

        assert_eq!(resolved.fg, Some(crate::style::Paint::Solid(Color::Red)));
        assert_eq!(resolved.bg, Some(crate::style::Paint::Solid(Color::Black)));
        assert_eq!(resolved.bold, Some(true));
    }

    #[test]
    fn disabled_style_overrides_per_tab_accent_style() {
        let resolved = resolve_draggable_accent_style(
            Style::new(),
            Style::new().fg(Color::Blue),
            Style::new().fg(Color::Red),
            Style::new().fg(Color::DarkGray),
            true,
        );

        assert_eq!(
            resolved.fg,
            Some(crate::style::Paint::Solid(Color::DarkGray))
        );
    }
}
