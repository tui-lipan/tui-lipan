use crate::render::buffer::Cell as BufferCell;
use crate::render::style::Color as RColor;
use crate::render::style::Modifier;
use unicode_width::UnicodeWidthStr;

use crate::backend::ratatui_backend::cell_extras::{copy_decoration, same_terminal_decoration};
use crate::backend::ratatui_backend::common::BufferSnapshot;
use crate::backend::ratatui_backend::common::{
    apply_effect_style_clipped, from_ratatui_color, to_ratatui_color, to_ratatui_rect,
};
use crate::backend::ratatui_backend::render::blend_ratatui_toward;
use crate::style::{ColorTransform, Rect, Style};
use crate::widgets::internal::AnimatedNode;

pub(crate) fn render_animated(
    f: &mut crate::render::Frame<'_>,
    node: &AnimatedNode,
    rect: Rect,
    clip_rect: Option<Rect>,
    underlay: Option<&BufferSnapshot>,
    terminal_bg: Option<crate::render::style::Color>,
) {
    let opacity = node.effective_opacity().clamp(0.0, 1.0);
    let has_fg_override = node.current_fg.is_some() || node.inherited_fg_exit.is_some();
    let has_bg_override = node.current_bg.is_some() || node.inherited_bg_exit.is_some();
    if opacity >= 1.0 && !has_fg_override && !has_bg_override {
        return;
    }

    if has_fg_override || has_bg_override {
        let mut draw_rect = rect;
        if let Some(clip) = clip_rect {
            draw_rect = draw_rect.intersection(&clip);
        }
        if !draw_rect.is_empty() {
            let r_rect = crate::backend::ratatui_backend::common::to_ratatui_rect(draw_rect);
            let intersection = f.area().intersection(r_rect);
            if intersection.width > 0 && intersection.height > 0 {
                let fg = node.current_fg.map(to_ratatui_color);
                let bg = node.current_bg.map(to_ratatui_color);
                let inherited_fg = node
                    .inherited_fg_exit
                    .as_ref()
                    .map(|exit| (exit.target, exit.progress.current().clamp(0.0, 1.0)));
                let inherited_bg = node
                    .inherited_bg_exit
                    .as_ref()
                    .map(|exit| (exit.target, exit.progress.current().clamp(0.0, 1.0)));
                let buf = f.buffer_mut();
                for y in intersection.y..intersection.y + intersection.height {
                    for x in intersection.x..intersection.x + intersection.width {
                        if let Some(cell) = buf.cell_mut((x, y)) {
                            if let Some(fg) = fg {
                                cell.fg = fg;
                            } else if let Some((target, progress)) = inherited_fg {
                                cell.fg = to_ratatui_color(
                                    from_ratatui_color(cell.fg).blend_toward(target, progress),
                                );
                            }
                            if let Some(bg) = bg {
                                cell.set_bg(bg);
                            } else if let Some((target, progress)) = inherited_bg {
                                cell.solid_background &= progress < 1.0;
                                let source = non_reset(cell.bg).or(terminal_bg).unwrap_or(cell.bg);
                                cell.bg = to_ratatui_color(
                                    from_ratatui_color(source).blend_toward(target, progress),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    if opacity >= 1.0 {
        return;
    }

    if node.opacity_target.is_none()
        && let Some(underlay) = underlay
    {
        composite_opacity_over_underlay(
            f,
            node.opacity_fg_only,
            rect,
            clip_rect,
            underlay,
            terminal_bg,
            opacity,
        );
        return;
    }

    let opacity_tf = if let Some(target) = node.opacity_target {
        ColorTransform::OpacityToward {
            factor: opacity.into(),
            target,
        }
    } else {
        ColorTransform::opacity(opacity)
    };

    let mut style = Style::new().transform_fg(opacity_tf);
    if !node.opacity_fg_only {
        style = style.transform_bg(opacity_tf);
    }

    apply_effect_style_clipped(f, rect, style, clip_rect, terminal_bg);
}

fn composite_opacity_over_underlay(
    f: &mut crate::render::Frame<'_>,
    fg_only: bool,
    rect: Rect,
    clip_rect: Option<Rect>,
    underlay: &BufferSnapshot,
    terminal_bg: Option<RColor>,
    opacity: f32,
) {
    let mut draw_rect = rect;
    if let Some(clip) = clip_rect {
        draw_rect = draw_rect.intersection(&clip);
    }
    if draw_rect.is_empty() {
        return;
    }

    let r_rect = to_ratatui_rect(draw_rect);
    let intersection = f.area().intersection(r_rect);
    if intersection.width == 0 || intersection.height == 0 {
        return;
    }

    let buf = f.buffer_mut();
    for y in intersection.y..intersection.y + intersection.height {
        // Whether the cell to the left ends up holding a wide glyph: the blank cell after one is
        // its hidden trailing half, not empty space.
        let mut after_wide = intersection
            .x
            .checked_sub(1)
            .and_then(|left| buf.cell((left, y)))
            .is_some_and(|left| left.symbol().width() > 1);
        for x in intersection.x..intersection.x + intersection.width {
            let Some(saved) = underlay.cell_at(x, y) else {
                continue;
            };
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };
            let continues_wide = after_wide;
            after_wide = cell.symbol().width() > 1;
            if !fg_only {
                cell.solid_background |= saved.solid_background;
            }
            if cells_match(cell, saved) {
                continue;
            }

            let mut dim_cell = false;
            if !fg_only {
                let source_fallback = non_reset(saved.bg).or(terminal_bg);
                let (bg, dim) =
                    blend_ratatui_toward(cell.bg, saved.bg, source_fallback, terminal_bg, opacity);
                cell.bg = bg;
                dim_cell |= dim;
            }

            // Each side's glyph keeps the share of its ink that its side of the blend has, and a
            // cell holds one glyph, so the stronger one is drawn: the underlay's fades out as the
            // layer's fades in, and they trade places at half opacity, where both are equally
            // faint. An opaque background (`fg_only`) hides the underlay's glyphs entirely.
            let shows_underlay = !fg_only
                && !continues_wide
                && shows_through(saved)
                && (opacity < 0.5 || is_blank(cell));
            let (ink, strength) = if shows_underlay {
                after_wide = false;
                cell.set_symbol(saved.symbol());
                copy_decoration(cell, saved);
                (saved.fg, 1.0 - opacity)
            } else {
                (cell.fg, opacity)
            };
            let fg_target = non_reset(cell.bg)
                .or_else(|| non_reset(saved.bg))
                .or(terminal_bg);
            let (fg, dim) = blend_ratatui_toward(
                ink,
                fg_target.unwrap_or(RColor::Reset),
                None,
                terminal_bg,
                strength,
            );
            cell.fg = fg;
            dim_cell |= dim;
            if dim_cell {
                cell.modifier.insert(crate::render::style::Modifier::DIM);
            }
        }
    }
}

/// Whether nothing is drawn in `cell` but its background.
fn is_blank(cell: &BufferCell) -> bool {
    cell.symbol() == " "
        && !cell
            .modifier
            .intersects(Modifier::UNDERLINED | Modifier::CROSSED_OUT | Modifier::REVERSED)
}

/// Whether an underlay cell's glyph can be drawn through a translucent layer on its own. A wide
/// glyph spans a neighbour the layer may be drawing, and a reversed one takes its background from
/// its foreground, which the blend would not follow.
fn shows_through(saved: &BufferCell) -> bool {
    !is_blank(saved) && saved.symbol().width() == 1 && !saved.modifier.contains(Modifier::REVERSED)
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::backend::terminal::Terminal;
    use crate::backend::terminal::TestBackend;
    use crate::render::style::Color as RColor;

    use super::render_animated;
    use crate::animation::{Easing, ExitAnimation};
    use crate::style::{Color, Rect};
    use crate::widgets::{Animated, Text};

    #[test]
    fn inherited_exit_colors_blend_from_the_rendered_child_colors() {
        let rect = Rect {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        };
        let mut node = crate::widgets::internal::AnimatedNode::from(
            Animated::new(Text::new("x")).auto_exit(
                ExitAnimation::new(100)
                    .keep_opacity()
                    .fg(Color::Rgb(220, 240, 200))
                    .bg(Color::Rgb(200, 220, 240))
                    .easing(Easing::Linear),
            ),
        );
        assert!(node.begin_auto_exit(None));
        node.tick(Duration::from_millis(50));
        assert!(node.current_fg.is_none() && node.current_bg.is_none());

        let backend = TestBackend::new(1, 1);
        let mut terminal = Terminal::new(backend).expect("terminal should initialize");
        terminal
            .draw(|frame| {
                let cell = frame.buffer_mut().cell_mut((0, 0)).expect("cell");
                cell.fg = RColor::Rgb(20, 40, 60);
                cell.bg = RColor::Reset;
                render_animated(
                    frame,
                    &node,
                    rect,
                    None,
                    None,
                    Some(RColor::Rgb(60, 40, 20)),
                );
            })
            .expect("draw should succeed");

        let cell = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(cell.fg, RColor::Rgb(120, 140, 130));
        assert_eq!(cell.bg, RColor::Rgb(130, 130, 130));
    }
}
