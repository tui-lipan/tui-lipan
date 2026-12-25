use crate::layout::measure::min_size_constrained;
use crate::style::Rect;

pub fn resolve_popover_rect(popover: &super::Popover, trigger: Rect, bounds: Rect) -> Rect {
    resolve_popover_rect_inner(popover, trigger, bounds, false)
}

/// Resolve the content rectangle for an `OverlayScope::Local` popover against its enclosing
/// local host.
///
/// The content stays mounted whenever `open` is true:
/// - If the host is empty, returns an empty rectangle (no paint, no hits).
/// - If a trigger-anchored popover's trigger lies outside the host, places the content relative
///   to the trigger without flipping or clamping so it scrolls away clipped by the host.
/// - For root-trigger popovers (`!allow_cover_trigger`), shrinks horizontal placements into
///   non-zero side space beside the trigger and returns an empty rectangle rather than clamping
///   over the trigger's entire visible area where the unclamped placement did not overlap it.
pub fn resolve_local_popover_rect(popover: &super::Popover, trigger: Rect, bounds: Rect) -> Rect {
    if bounds.is_empty() {
        return Rect {
            x: bounds.x,
            y: bounds.y,
            w: 0,
            h: 0,
        };
    }
    resolve_popover_rect_inner(popover, trigger, bounds, true)
}

fn trigger_in_host(trigger: Rect, bounds: Rect) -> bool {
    if bounds.is_empty() {
        return false;
    }
    if !trigger.is_empty() {
        return !trigger.intersection(&bounds).is_empty();
    }
    // A zero-width or zero-height trigger (e.g. a Spacer or caret anchor_area)
    // counts as a point or segment inside the host.
    let bx1 = i32::from(bounds.x);
    let by1 = i32::from(bounds.y);
    let bx2 = bx1 + i32::from(bounds.w);
    let by2 = by1 + i32::from(bounds.h);
    let tx1 = i32::from(trigger.x);
    let ty1 = i32::from(trigger.y);
    let tx2 = tx1 + i32::from(trigger.w);
    let ty2 = ty1 + i32::from(trigger.h);
    let x_in = if trigger.w == 0 {
        tx1 >= bx1 && tx1 <= bx2
    } else {
        tx1 < bx2 && tx2 > bx1
    };
    let y_in = if trigger.h == 0 {
        ty1 >= by1 && ty1 <= by2
    } else {
        ty1 < by2 && ty2 > by1
    };
    x_in && y_in
}

fn resolve_popover_rect_inner(
    popover: &super::Popover,
    trigger: Rect,
    bounds: Rect,
    local_host: bool,
) -> Rect {
    let trigger = match (popover.anchor, popover.anchor_area) {
        (Some((x, y)), _) => Rect {
            x: x as i16,
            y: y as i16,
            w: 0,
            h: 0,
        },
        (None, Some(area)) => Rect {
            x: trigger.x.saturating_add(area.x),
            y: trigger.y.saturating_add(area.y),
            w: area.w,
            h: area.h,
        },
        (None, None) => trigger,
    };

    let max_width = popover
        .max_width
        .and_then(|width| width.resolve_as_max(bounds.w))
        .unwrap_or(bounds.w)
        .min(bounds.w);
    let (mut width, mut height) = resolve_popover_size(popover, trigger, max_width, bounds.h);

    let mut placement = popover.placement;
    let mut offset_x = popover.offset.x as i32;
    let mut offset_y = popover.offset.y as i32;

    // Trigger scrolled out of the local host: place relative to the trigger without flipping
    // or clamping so the content stays mounted and scrolls away clipped by the host.
    if local_host && popover.anchor.is_none() && !trigger_in_host(trigger, bounds) {
        let pos = popover_position_for_placement(placement, trigger, width, height);
        let x = pos.0 + offset_x;
        let y = pos.1 + offset_y;
        return Rect {
            x: x.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            y: y.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            w: width,
            h: height,
        };
    }

    let bounds_left = bounds.x as i32;
    let bounds_top = bounds.y as i32;
    let bounds_right = bounds.x as i32 + bounds.w as i32;
    let bounds_bottom = bounds.y as i32 + bounds.h as i32;

    let mut pos = popover_position_for_placement(placement, trigger, width, height);

    if popover.auto_flip {
        // The offset belongs to the placement: a gap that pushes an above popover up must push a
        // flipped one down, or the flip lands the popover back on its trigger.
        let x = pos.0 + offset_x;
        let y = pos.1 + offset_y;
        let x2 = x + width as i32;
        let y2 = y + height as i32;
        let trigger_top = trigger.y as i32;
        let trigger_bottom = trigger.y as i32 + trigger.h as i32;
        let trigger_left = trigger.x as i32;
        let trigger_right = trigger.x as i32 + trigger.w as i32;
        let (above_space, below_space, left_space, right_space) = if local_host {
            (
                trigger_top.saturating_sub(bounds_top).max(0),
                bounds_bottom.saturating_sub(trigger_bottom).max(0),
                trigger_left.saturating_sub(bounds_left).max(0),
                bounds_right.saturating_sub(trigger_right).max(0),
            )
        } else {
            (
                trigger_top.saturating_sub(bounds_top),
                bounds_bottom.saturating_sub(trigger_bottom),
                trigger_left.saturating_sub(bounds_left),
                bounds_right.saturating_sub(trigger_right),
            )
        };
        // A flip carries the gap to the other side, so both sides lose the same amount to it and
        // comparing the raw space on each side decides which one fits more. Horizontal flips keep
        // flipping on a tie, as they always did; only a clearly smaller side is refused.

        placement = match placement {
            super::PopoverPlacement::BelowStart
            | super::PopoverPlacement::BelowCenter
            | super::PopoverPlacement::BelowEnd
                if y2 > bounds_bottom && above_space > below_space =>
            {
                offset_y = -offset_y;
                popover_flip_vertical(placement)
            }
            super::PopoverPlacement::AboveStart
            | super::PopoverPlacement::AboveCenter
            | super::PopoverPlacement::AboveEnd
                if y < bounds_top && below_space > above_space =>
            {
                offset_y = -offset_y;
                popover_flip_vertical(placement)
            }
            super::PopoverPlacement::RightStart
            | super::PopoverPlacement::RightCenter
            | super::PopoverPlacement::RightEnd
                if x2 > bounds_right && left_space >= right_space =>
            {
                offset_x = -offset_x;
                popover_flip_horizontal(placement)
            }
            super::PopoverPlacement::LeftStart
            | super::PopoverPlacement::LeftCenter
            | super::PopoverPlacement::LeftEnd
                if x < bounds_left && right_space >= left_space =>
            {
                offset_x = -offset_x;
                popover_flip_horizontal(placement)
            }
            _ => placement,
        };

        pos = popover_position_for_placement(placement, trigger, width, height);
    }

    // A point anchor has no trigger to keep in view, so a clamped popover keeps its full height and
    // slides over the point instead of shrinking into the space on one side of it.
    let slides_over_anchor = popover.anchor.is_some() && popover.clamp;
    if !slides_over_anchor
        && let Some(available_height) =
            vertical_space_for_placement(placement, trigger, bounds, local_host)
                // Keep the requested gap by shrinking the content, but never below one row.
                .map(|space| {
                    space
                        .saturating_sub(vertical_gap(placement, offset_y))
                        .max(space.min(1))
                })
        && available_height < height
        && !(local_host
            && available_height == 0
            && i32::from(trigger.y) < bounds_top
            && i32::from(trigger.y) + i32::from(trigger.h) > bounds_bottom)
    {
        (width, height) = resolve_popover_size(popover, trigger, max_width, available_height);
        pos = popover_position_for_placement(placement, trigger, width, height);
    }

    // In local scope, root-trigger horizontal placements shrink into the space beside the
    // trigger instead of clamping over it. Submenus (`allow_cover_trigger`) keep their usable
    // width and slide over their parent menu, just as they do in RootPortal.
    if local_host
        && !popover.allow_cover_trigger
        && !slides_over_anchor
        && let Some(available_width) = horizontal_space_for_placement(placement, trigger, bounds)
            .map(|space| {
                space
                    .saturating_sub(horizontal_gap(placement, offset_x))
                    .max(space.min(1))
            })
        && available_width > 0
        && available_width < width
    {
        let capped_max_w = max_width.min(available_width);
        (width, height) = resolve_popover_size(popover, trigger, capped_max_w, bounds.h);
        pos = popover_position_for_placement(placement, trigger, width, height);
    }

    let mut x = pos.0 + offset_x;
    let mut y = pos.1 + offset_y;
    let unclamped_rect = Rect {
        x: x.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        y: y.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        w: width,
        h: height,
    };

    if popover.clamp {
        let max_x = (bounds_right - width as i32).max(bounds_left);
        let max_y = (bounds_bottom - height as i32).max(bounds_top);
        x = x.max(bounds_left).min(max_x);
        y = y.max(bounds_top).min(max_y);
    }

    let resolved = Rect {
        x: x.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        y: y.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        w: width,
        h: height,
    };

    if local_host {
        if resolved.is_empty() {
            return Rect {
                x: bounds.x,
                y: bounds.y,
                w: 0,
                h: 0,
            };
        }
        // Clamping to a tight local host must never cover a root trigger's entire visible
        // area where the unclamped placement did not overlap it. Keep it mounted with an
        // empty rect so state and focus survive with no paint and no hits.
        if !popover.allow_cover_trigger
            && popover.anchor.is_none()
            && unclamped_rect.intersection(&trigger).is_empty()
            && !resolved.intersection(&trigger).is_empty()
            && resolved.intersection(&trigger) == trigger.intersection(&bounds)
        {
            return Rect {
                x: bounds.x,
                y: bounds.y,
                w: 0,
                h: 0,
            };
        }
    }

    resolved
}

fn resolve_popover_size(
    popover: &super::Popover,
    trigger: Rect,
    max_width: u16,
    max_height: u16,
) -> (u16, u16) {
    let (cw, ch) = min_size_constrained(&popover.content, Some(max_width), Some(max_height));
    let width = if popover.fit_trigger_width {
        trigger.w.min(max_width)
    } else if popover.min_trigger_width {
        cw.max(trigger.w).min(max_width)
    } else {
        cw.min(max_width)
    };
    (width, ch.min(max_height))
}

fn vertical_space_for_placement(
    placement: super::PopoverPlacement,
    trigger: Rect,
    bounds: Rect,
    floor_zero: bool,
) -> Option<u16> {
    let bounds_top = bounds.y as i32;
    let bounds_bottom = bounds.y as i32 + bounds.h as i32;
    let trigger_top = trigger.y as i32;
    let trigger_bottom = trigger.y as i32 + trigger.h as i32;

    match placement {
        super::PopoverPlacement::AboveStart
        | super::PopoverPlacement::AboveCenter
        | super::PopoverPlacement::AboveEnd => {
            let diff = trigger_top.saturating_sub(bounds_top);
            Some(if floor_zero {
                diff.max(0) as u16
            } else {
                diff as u16
            })
        }
        super::PopoverPlacement::BelowStart
        | super::PopoverPlacement::BelowCenter
        | super::PopoverPlacement::BelowEnd => {
            let diff = bounds_bottom.saturating_sub(trigger_bottom);
            Some(if floor_zero {
                diff.max(0) as u16
            } else {
                diff as u16
            })
        }
        _ => None,
    }
}

fn horizontal_space_for_placement(
    placement: super::PopoverPlacement,
    trigger: Rect,
    bounds: Rect,
) -> Option<u16> {
    let bounds_left = bounds.x as i32;
    let bounds_right = bounds.x as i32 + bounds.w as i32;
    let trigger_left = trigger.x as i32;
    let trigger_right = trigger.x as i32 + trigger.w as i32;

    match placement {
        super::PopoverPlacement::LeftStart
        | super::PopoverPlacement::LeftCenter
        | super::PopoverPlacement::LeftEnd => {
            Some(trigger_left.saturating_sub(bounds_left).max(0) as u16)
        }
        super::PopoverPlacement::RightStart
        | super::PopoverPlacement::RightCenter
        | super::PopoverPlacement::RightEnd => {
            Some(bounds_right.saturating_sub(trigger_right).max(0) as u16)
        }
        _ => None,
    }
}

/// Rows an offset puts between a vertical placement and its trigger; an offset toward the trigger
/// reserves nothing.
fn vertical_gap(placement: super::PopoverPlacement, offset_y: i32) -> u16 {
    let away = match placement {
        super::PopoverPlacement::AboveStart
        | super::PopoverPlacement::AboveCenter
        | super::PopoverPlacement::AboveEnd => -offset_y,
        super::PopoverPlacement::BelowStart
        | super::PopoverPlacement::BelowCenter
        | super::PopoverPlacement::BelowEnd => offset_y,
        _ => 0,
    };
    u16::try_from(away.max(0)).unwrap_or(u16::MAX)
}

/// Columns an offset puts between a horizontal placement and its trigger; an offset toward the
/// trigger reserves nothing.
fn horizontal_gap(placement: super::PopoverPlacement, offset_x: i32) -> u16 {
    let away = match placement {
        super::PopoverPlacement::LeftStart
        | super::PopoverPlacement::LeftCenter
        | super::PopoverPlacement::LeftEnd => -offset_x,
        super::PopoverPlacement::RightStart
        | super::PopoverPlacement::RightCenter
        | super::PopoverPlacement::RightEnd => offset_x,
        _ => 0,
    };
    u16::try_from(away.max(0)).unwrap_or(u16::MAX)
}

fn popover_position_for_placement(
    placement: super::PopoverPlacement,
    trigger: Rect,
    width: u16,
    height: u16,
) -> (i32, i32) {
    let tx = trigger.x as i32;
    let ty = trigger.y as i32;
    let tw = trigger.w as i32;
    let th = trigger.h as i32;
    let w = width as i32;
    let h = height as i32;

    let align_x_start = tx;
    let align_x_center = tx + (tw - w) / 2;
    let align_x_end = tx + tw - w;

    let align_y_start = ty;
    let align_y_center = ty + (th - h) / 2;
    let align_y_end = ty + th - h;

    match placement {
        super::PopoverPlacement::BelowStart => (align_x_start, ty + th),
        super::PopoverPlacement::BelowCenter => (align_x_center, ty + th),
        super::PopoverPlacement::BelowEnd => (align_x_end, ty + th),
        super::PopoverPlacement::AboveStart => (align_x_start, ty - h),
        super::PopoverPlacement::AboveCenter => (align_x_center, ty - h),
        super::PopoverPlacement::AboveEnd => (align_x_end, ty - h),
        super::PopoverPlacement::RightStart => (tx + tw, align_y_start),
        super::PopoverPlacement::RightCenter => (tx + tw, align_y_center),
        super::PopoverPlacement::RightEnd => (tx + tw, align_y_end),
        super::PopoverPlacement::LeftStart => (tx - w, align_y_start),
        super::PopoverPlacement::LeftCenter => (tx - w, align_y_center),
        super::PopoverPlacement::LeftEnd => (tx - w, align_y_end),
    }
}

fn popover_flip_vertical(placement: super::PopoverPlacement) -> super::PopoverPlacement {
    match placement {
        super::PopoverPlacement::BelowStart => super::PopoverPlacement::AboveStart,
        super::PopoverPlacement::BelowCenter => super::PopoverPlacement::AboveCenter,
        super::PopoverPlacement::BelowEnd => super::PopoverPlacement::AboveEnd,
        super::PopoverPlacement::AboveStart => super::PopoverPlacement::BelowStart,
        super::PopoverPlacement::AboveCenter => super::PopoverPlacement::BelowCenter,
        super::PopoverPlacement::AboveEnd => super::PopoverPlacement::BelowEnd,
        other => other,
    }
}

fn popover_flip_horizontal(placement: super::PopoverPlacement) -> super::PopoverPlacement {
    match placement {
        super::PopoverPlacement::LeftStart => super::PopoverPlacement::RightStart,
        super::PopoverPlacement::LeftCenter => super::PopoverPlacement::RightCenter,
        super::PopoverPlacement::LeftEnd => super::PopoverPlacement::RightEnd,
        super::PopoverPlacement::RightStart => super::PopoverPlacement::LeftStart,
        super::PopoverPlacement::RightCenter => super::PopoverPlacement::LeftCenter,
        super::PopoverPlacement::RightEnd => super::PopoverPlacement::LeftEnd,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_popover_rect;
    use crate::style::{Length, Rect};
    use crate::widgets::{Popover, PopoverPlacement, Spacer, Text};

    #[test]
    fn anchor_area_places_the_popover_against_an_area_of_the_trigger() {
        let popover = Popover::new()
            .content(Text::new("rust"))
            .placement(PopoverPlacement::AboveStart)
            .min_trigger_width(false)
            .anchor_area(Rect {
                x: 3,
                y: 4,
                w: 1,
                h: 1,
            });
        let trigger = Rect {
            x: 10,
            y: 5,
            w: 40,
            h: 12,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };

        let rect = resolve_popover_rect(&popover, trigger, bounds);

        assert_eq!((rect.x, rect.y, rect.w, rect.h), (13, 8, 4, 1));
    }

    #[test]
    fn min_trigger_width_allows_content_to_exceed_trigger_width() {
        let popover = Popover::new()
            .content(Text::new("012345678901234567890123456789"))
            .placement(PopoverPlacement::BelowStart);

        let rect = resolve_popover_rect(
            &popover,
            Rect {
                x: 2,
                y: 2,
                w: 12,
                h: 1,
            },
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );

        assert_eq!(rect.w, 30);
    }

    #[test]
    fn fit_trigger_width_uses_exact_trigger_width() {
        let popover = Popover::new()
            .content(Spacer::new().width(Length::Px(30)))
            .fit_trigger_width(true)
            .placement(PopoverPlacement::BelowStart);

        let rect = resolve_popover_rect(
            &popover,
            Rect {
                x: 2,
                y: 2,
                w: 12,
                h: 1,
            },
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );

        assert_eq!(rect.w, 12);
    }

    #[test]
    fn max_width_caps_content_and_trigger_min_width() {
        let popover = Popover::new()
            .content(Text::new("012345678901234567890123456789"))
            .max_width(Length::Px(14))
            .placement(PopoverPlacement::BelowStart);

        let rect = resolve_popover_rect(
            &popover,
            Rect {
                x: 2,
                y: 2,
                w: 20,
                h: 1,
            },
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );

        assert_eq!(rect.w, 14);
    }

    #[test]
    fn below_start_uses_trigger_left_and_bottom_edge() {
        let popover = Popover::new()
            .content(Text::new("wide"))
            .min_trigger_width(false)
            .placement(PopoverPlacement::BelowStart)
            .auto_flip(false)
            .clamp(false);

        let trigger = Rect {
            x: 10,
            y: 4,
            w: 6,
            h: 3,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let rect = resolve_popover_rect(&popover, trigger, bounds);

        assert_eq!(rect.x, 10);
        assert_eq!(rect.y, 7);
        assert_eq!(rect.w, 4);
        assert_eq!(rect.h, 1);
    }

    #[test]
    fn above_end_aligns_right_edge_with_trigger() {
        let popover = Popover::new()
            .content(Text::new("wide"))
            .min_trigger_width(false)
            .placement(PopoverPlacement::AboveEnd)
            .auto_flip(false)
            .clamp(false);

        let trigger = Rect {
            x: 10,
            y: 4,
            w: 6,
            h: 3,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let rect = resolve_popover_rect(&popover, trigger, bounds);

        assert_eq!(rect.x + rect.w as i16, trigger.x + trigger.w as i16);
        assert_eq!(rect.y + rect.h as i16, trigger.y);
    }

    #[test]
    fn right_center_centers_popover_vertically_on_trigger() {
        let popover = Popover::new()
            .content(Text::new("x"))
            .min_trigger_width(false)
            .placement(PopoverPlacement::RightCenter)
            .auto_flip(false)
            .clamp(false);

        let trigger = Rect {
            x: 5,
            y: 5,
            w: 3,
            h: 5,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let rect = resolve_popover_rect(&popover, trigger, bounds);

        assert_eq!(rect.x, trigger.x + trigger.w as i16);
        assert_eq!(rect.y, trigger.y + ((trigger.h - rect.h) / 2) as i16);
    }

    #[test]
    fn a_point_anchored_popover_slides_into_view_instead_of_shrinking() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 30,
        };
        // 19 rows fit neither the 12 rows below the point nor the 17 above it, but fit the bounds.
        let content = (1..=19)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let rect = resolve_popover_rect(
            &Popover::new()
                .content(Text::new(content))
                .min_trigger_width(false)
                .placement(PopoverPlacement::BelowStart)
                .offset((0, 1))
                .anchor(Some((4, 17))),
            Rect::default(),
            bounds,
        );

        assert_eq!(rect.h, 19, "every row stays visible");
        assert!(rect.y >= 0 && rect.y + rect.h as i16 <= 30, "{rect:?}");
    }

    #[test]
    fn auto_flip_moves_below_start_to_above_start_when_overflowing_bottom() {
        let trigger = Rect {
            x: 2,
            y: 9,
            w: 3,
            h: 2,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 10,
        };

        let no_flip = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("abc"))
                .min_trigger_width(false)
                .placement(PopoverPlacement::BelowStart)
                .auto_flip(false)
                .clamp(false),
            trigger,
            bounds,
        );
        let flipped = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("abc"))
                .min_trigger_width(false)
                .placement(PopoverPlacement::BelowStart)
                .auto_flip(true)
                .clamp(false),
            trigger,
            bounds,
        );

        assert_eq!(no_flip.y, trigger.y + trigger.h as i16);
        assert_eq!(flipped.y + flipped.h as i16, trigger.y);
    }

    #[test]
    fn above_start_shrinks_to_available_space_when_auto_flip_disabled() {
        let trigger = Rect {
            x: 2,
            y: 4,
            w: 8,
            h: 2,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        };

        let rect = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("1\n2\n3\n4\n5\n6\n7\n8\n9\n10"))
                .fit_trigger_width(true)
                .placement(PopoverPlacement::AboveStart)
                .auto_flip(false)
                .clamp(false),
            trigger,
            bounds,
        );

        assert_eq!(rect.y, bounds.y);
        assert_eq!(rect.h, trigger.y as u16);
        assert_eq!(rect.y + rect.h as i16, trigger.y);
    }

    #[test]
    fn below_start_shrinks_to_available_space_when_auto_flip_disabled() {
        let trigger = Rect {
            x: 2,
            y: 7,
            w: 8,
            h: 2,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        };

        let rect = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("1\n2\n3\n4\n5\n6\n7\n8\n9\n10"))
                .fit_trigger_width(true)
                .placement(PopoverPlacement::BelowStart)
                .auto_flip(false)
                .clamp(false),
            trigger,
            bounds,
        );

        assert_eq!(rect.y, trigger.y + trigger.h as i16);
        assert_eq!(rect.h, bounds.h - (trigger.y as u16 + trigger.h));
        assert_eq!(rect.y + rect.h as i16, bounds.y + bounds.h as i16);
    }

    #[test]
    fn offset_is_applied_then_position_is_clamped_to_bounds() {
        let trigger = Rect {
            x: 8,
            y: 4,
            w: 2,
            h: 1,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 6,
        };

        let unclamped = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("wide"))
                .min_trigger_width(false)
                .placement(PopoverPlacement::BelowStart)
                .offset((2, 2))
                .auto_flip(false)
                .clamp(false),
            trigger,
            bounds,
        );
        let clamped = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("wide"))
                .min_trigger_width(false)
                .placement(PopoverPlacement::BelowStart)
                .offset((2, 2))
                .auto_flip(false)
                .clamp(true),
            trigger,
            bounds,
        );

        assert_eq!(unclamped.x, 10);
        assert_eq!(unclamped.y, 7);
        assert_eq!(clamped.x, 6);
        assert_eq!(clamped.y, 5);
        assert!(clamped.x >= bounds.x);
        assert!(clamped.y >= bounds.y);
        assert!(clamped.x + clamped.w as i16 <= bounds.x + bounds.w as i16);
        assert!(clamped.y + clamped.h as i16 <= bounds.y + bounds.h as i16);
    }

    #[test]
    fn horizontal_overflow_from_the_offset_does_not_flip_onto_a_smaller_side() {
        // Overflowing only because of the gap, with no room on the left: stay right and let the
        // clamp shrink the gap rather than flip over the trigger.
        let trigger = Rect {
            x: 1,
            y: 0,
            w: 1,
            h: 1,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        };
        let popover = Popover::new()
            .content(Text::new("x".repeat(17)))
            .min_trigger_width(false)
            .placement(PopoverPlacement::RightStart)
            .offset((2, 0))
            .auto_flip(true);
        let rect = resolve_popover_rect(&popover, trigger, bounds);
        assert!(rect.x >= 2, "must not cover the trigger: {rect:?}");
    }

    #[test]
    fn vertical_gap_survives_limited_space_by_shrinking_content() {
        let trigger = Rect {
            x: 0,
            y: 10,
            w: 4,
            h: 1,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 11,
        };
        let popover = Popover::new()
            .content(Text::new("tip").height(Length::Px(20)))
            .placement(PopoverPlacement::AboveStart)
            .offset((0, -1))
            .auto_flip(false);
        let rect = resolve_popover_rect(&popover, trigger, bounds);
        assert_eq!(rect.y, 0);
        assert_eq!(
            rect.y + rect.h as i16,
            9,
            "one row of gap above the trigger: {rect:?}"
        );
    }

    #[test]
    fn auto_flip_mirrors_the_offset_so_the_gap_stays_off_the_trigger() {
        let trigger = Rect {
            x: 10,
            y: 1,
            w: 1,
            h: 1,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 20,
        };
        let popover = Popover::new()
            .content(Text::new("tip").height(Length::Px(3)))
            .placement(PopoverPlacement::AboveCenter)
            .offset((0, -1))
            .auto_flip(true);
        let rect = resolve_popover_rect(&popover, trigger, bounds);
        assert_eq!(
            rect.y, 3,
            "flipped below with the one-row gap kept: {rect:?}"
        );
    }

    #[test]
    fn auto_flip_stays_below_when_above_has_less_space() {
        // Trigger at y=0..3 inside an 8-row viewport -> 0 rows above, 5 rows below.
        // A 7-row popover overflows below, so auto_flip must keep it below (shrunk to 5)
        // instead of flipping above into 0 rows.
        let trigger = Rect {
            x: 2,
            y: 0,
            w: 10,
            h: 3,
        };
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };

        let rect = resolve_popover_rect(
            &Popover::new()
                .content(Text::new("1\n2\n3\n4\n5\n6\n7"))
                .fit_trigger_width(true)
                .placement(PopoverPlacement::BelowStart)
                .auto_flip(true)
                .clamp(true),
            trigger,
            bounds,
        );

        assert_eq!(rect.y, 3);
        assert_eq!(rect.h, 5);
    }

    #[test]
    fn root_portal_overhanging_triggers_match_main_placement() {
        // Expected rects taken directly from da5b3b71's resolve_popover_rect.
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 10,
        };
        let cases: &[(&str, Rect, PopoverPlacement, bool, Rect)] = &[
            (
                "overhang top+bottom BelowStart flip",
                Rect {
                    x: 0,
                    y: -3,
                    w: 30,
                    h: 40,
                },
                PopoverPlacement::BelowStart,
                true,
                Rect {
                    x: 0,
                    y: 0,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang bottom BelowStart no-flip",
                Rect {
                    x: 2,
                    y: 8,
                    w: 6,
                    h: 6,
                },
                PopoverPlacement::BelowStart,
                false,
                Rect {
                    x: 2,
                    y: 7,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang top AboveStart no-flip",
                Rect {
                    x: 2,
                    y: -4,
                    w: 6,
                    h: 6,
                },
                PopoverPlacement::AboveStart,
                false,
                Rect {
                    x: 2,
                    y: 0,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang left LeftStart flip",
                Rect {
                    x: -4,
                    y: 2,
                    w: 6,
                    h: 1,
                },
                PopoverPlacement::LeftStart,
                true,
                Rect {
                    x: 2,
                    y: 2,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang left LeftStart no-flip",
                Rect {
                    x: -4,
                    y: 2,
                    w: 6,
                    h: 1,
                },
                PopoverPlacement::LeftStart,
                false,
                Rect {
                    x: 0,
                    y: 2,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang right RightStart flip",
                Rect {
                    x: 28,
                    y: 2,
                    w: 6,
                    h: 1,
                },
                PopoverPlacement::RightStart,
                true,
                Rect {
                    x: 21,
                    y: 2,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang right RightStart no-flip",
                Rect {
                    x: 28,
                    y: 2,
                    w: 6,
                    h: 1,
                },
                PopoverPlacement::RightStart,
                false,
                Rect {
                    x: 23,
                    y: 2,
                    w: 7,
                    h: 3,
                },
            ),
            (
                "overhang left+right RightStart flip",
                Rect {
                    x: -5,
                    y: 2,
                    w: 40,
                    h: 1,
                },
                PopoverPlacement::RightStart,
                true,
                Rect {
                    x: 0,
                    y: 2,
                    w: 7,
                    h: 3,
                },
            ),
        ];

        for &(label, trigger, placement, auto_flip, expected) in cases {
            let pop = Popover::new()
                .content(Text::new("Popup01\nPopup02\nPopup03"))
                .min_trigger_width(false)
                .placement(placement)
                .auto_flip(auto_flip)
                .clamp(true);
            let actual = resolve_popover_rect(&pop, trigger, bounds);
            assert_eq!(actual, expected, "RootPortal case {label:?}");
        }
    }
}
