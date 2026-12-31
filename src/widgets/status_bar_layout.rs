//! Internal status bar layout primitive.

use crate::core::element::{Element, ElementKind};
use crate::core::node::{NodeId, NodeKind, WidgetNode};
use crate::layout::measure::min_size_constrained;
use crate::layout::reconcile::{
    ElementReconcile, ReconcileCtx, reconcile_element, resolve_rect_with_auto,
};
use crate::layout::tag::can_reuse;
use crate::style::{LayoutConstraints, Length, Padding, Rect, Style};
use crate::widgets::StatusBar;

#[derive(Clone)]
pub(crate) struct StatusBarLayout {
    pub(crate) priorities: Option<Box<[Vec<u8>; 3]>>,
    pub(crate) rounded: bool,
    pub(crate) inset_ends: bool,
    pub(crate) reserve_center_space: bool,
    pub(crate) left: Box<Element>,
    pub(crate) center: Box<Element>,
    pub(crate) right: Box<Element>,
    pub(crate) style: Style,
    pub(crate) padding: Padding,
    pub(crate) gap: u16,
    pub(crate) width: Length,
    pub(crate) height: Length,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StatusBarLayoutNode {
    #[cfg_attr(not(feature = "native-render"), allow(dead_code))]
    pub(crate) rounded: bool,
    #[cfg_attr(not(feature = "native-render"), allow(dead_code))]
    pub(crate) inset_ends: bool,
    pub(crate) style: Style,
    pub(crate) padding: Padding,
}

impl WidgetNode for StatusBarLayoutNode {}

impl From<StatusBarLayout> for Element {
    fn from(layout: StatusBarLayout) -> Self {
        Element::new(ElementKind::StatusBarLayout(layout))
    }
}

pub(crate) fn measure_status_bar_layout(
    layout: &StatusBarLayout,
    max_w: Option<u16>,
    max_h: Option<u16>,
) -> (u16, u16) {
    let inner_max_w = max_w.map(|w| w.saturating_sub(layout.padding.horizontal()));
    let inner_max_h = max_h.map(|h| h.saturating_sub(layout.padding.vertical()));

    let (left_w, left_h) = min_size_constrained(&layout.left, inner_max_w, inner_max_h);
    let (center_w, center_h) = min_size_constrained(&layout.center, inner_max_w, inner_max_h);
    let (right_w, right_h) = min_size_constrained(&layout.right, inner_max_w, inner_max_h);

    let side_w = left_w.max(right_w);
    let content_width =
        if layout.priorities.is_some() && center_w == 0 && !layout.reserve_center_space {
            left_w
                .saturating_add(right_w)
                .saturating_add(if left_w > 0 && right_w > 0 {
                    layout.gap
                } else {
                    0
                })
        } else {
            center_w
                .saturating_add(layout.gap.saturating_mul(2))
                .saturating_add(side_w.saturating_mul(2))
        };
    let width = layout.padding.horizontal().saturating_add(content_width);
    let height = layout
        .padding
        .vertical()
        .saturating_add(left_h.max(center_h).max(right_h));

    (width, height)
}

// build_section creates one HStack, optionally wrapped in a text theme.
// Work on expanded children so nested components have a real measured width.
fn section_items(section: &Element) -> &[Element] {
    match &section.kind {
        ElementKind::ThemeProvider(provider) => section_items(&provider.child),
        ElementKind::HStack(stack) => &stack.children,
        _ => &[],
    }
}

fn retained_section(section: &Element, keep: &[bool]) -> Element {
    match &section.kind {
        ElementKind::ThemeProvider(provider) => Element::new(ElementKind::ThemeProvider(Box::new(
            crate::core::element::ThemeProviderElement {
                theme: provider.theme.clone(),
                child: retained_section(&provider.child, keep),
            },
        ))),
        ElementKind::HStack(stack) => {
            let children = stack
                .children
                .iter()
                .zip(keep)
                .filter(|(_, retain)| **retain)
                .map(|(item, _)| item.clone())
                .collect();
            crate::widgets::HStack {
                props: stack.props.clone(),
                children,
            }
            .into()
        }
        _ => section.clone(),
    }
}

impl StatusBarLayout {
    fn fits(&self, [left, center, right]: [u16; 3], width: u16) -> bool {
        if center == 0 && !self.reserve_center_space {
            let gap = if left > 0 && right > 0 { self.gap } else { 0 };
            return u32::from(left) + u32::from(right) + u32::from(gap) <= u32::from(width);
        }
        let (l, r) = StatusBar::side_widths(width, center, self.gap);
        center <= width && left <= l && right <= r
    }

    fn retain_items(&self, priorities: &[Vec<u8>; 3], width: u16) -> ([Element; 3], [u16; 3]) {
        let sections = [
            self.left.as_ref(),
            self.center.as_ref(),
            self.right.as_ref(),
        ];
        let mut order = Vec::new();
        let mut keep = sections.map(|section| vec![false; section_items(section).len()]);
        for (lane, section) in sections.iter().enumerate() {
            for (index, item) in section_items(section).iter().enumerate() {
                let priority = priorities[lane].get(index).copied().unwrap_or_default();
                order.push((priority, lane, index, item));
            }
        }
        order.sort_by_key(|&(priority, ..)| std::cmp::Reverse(priority));
        let mut widths = [0u16; 3];
        for (_, lane, index, item) in order {
            let item_width = min_size_constrained(item, None, None).0;
            let gap = if widths[lane] > 0 { self.gap } else { 0 };
            let Some(sum) = widths[lane]
                .checked_add(gap)
                .and_then(|w| w.checked_add(item_width))
            else {
                continue;
            };
            let mut candidate = widths;
            candidate[lane] = sum;
            if item_width > 0 && self.fits(candidate, width) {
                keep[lane][index] = true;
                widths = candidate;
            }
        }
        (
            std::array::from_fn(|i| retained_section(sections[i], &keep[i])),
            widths,
        )
    }
}

pub(crate) struct StatusBarLayoutReconcile<'a> {
    pub id: NodeId,
    pub layout: &'a StatusBarLayout,
    pub rect: Rect,
    pub constraints: &'a LayoutConstraints,
}

pub(crate) fn reconcile_status_bar_layout(
    ctx: &mut ReconcileCtx<'_>,
    args: StatusBarLayoutReconcile<'_>,
) -> NodeId {
    let StatusBarLayoutReconcile {
        id,
        layout,
        rect,
        constraints,
    } = args;
    let (min_w, min_h) = measure_status_bar_layout(layout, Some(rect.w), Some(rect.h));
    let rect = resolve_rect_with_auto(rect, constraints, layout.width, layout.height, min_w, min_h);

    let old_children = {
        let node = ctx.tree.node_mut(id);
        node.rect = rect;
        node.kind = NodeKind::StatusBarLayout(StatusBarLayoutNode {
            rounded: layout.rounded,
            inset_ends: layout.inset_ends,
            style: layout.style,
            padding: layout.padding,
        });
        std::mem::take(&mut node.children)
    };

    let inner = rect.inner(false, layout.padding);
    let retained = layout
        .priorities
        .as_ref()
        .map(|priorities| layout.retain_items(priorities, inner.w));
    let ([left, center, right], [left_width, center_w, right_width]) =
        if let Some((sections, widths)) = &retained {
            (sections.each_ref(), *widths)
        } else {
            let center_w = min_size_constrained(&layout.center, Some(inner.w), Some(inner.h))
                .0
                .min(inner.w);
            let (left, right) = StatusBar::side_widths(inner.w, center_w, layout.gap);
            (
                [
                    layout.left.as_ref(),
                    layout.center.as_ref(),
                    layout.right.as_ref(),
                ],
                [left, center_w, right],
            )
        };
    let center_x = inner.x.saturating_add_unsigned((inner.w - center_w) / 2);
    let right_start = inner.x.saturating_add_unsigned(inner.w - right_width);

    let left_rect = Rect {
        x: inner.x,
        y: inner.y,
        w: left_width,
        h: inner.h,
    };
    let center_rect = Rect {
        x: center_x,
        y: inner.y,
        w: center_w,
        h: inner.h,
    };
    let right_rect = Rect {
        x: right_start,
        y: inner.y,
        w: right_width,
        h: inner.h,
    };

    let mut claimed_reuse_ids = Vec::with_capacity(3);
    let mut find_reuse = |el: &Element| {
        let reuse_id = old_children.iter().copied().find(|cid| {
            ctx.tree.is_valid(*cid)
                && !claimed_reuse_ids.contains(cid)
                && can_reuse(ctx.tree.node(*cid), el)
        });
        if let Some(id) = reuse_id {
            claimed_reuse_ids.push(id);
        }
        reuse_id
    };

    let reuse_left = find_reuse(left);
    let reuse_center = find_reuse(center);
    let reuse_right = find_reuse(right);

    let mut new_children = old_children;
    new_children.clear();

    let prev_local_host_bounds = ctx.overlay_state.push_local_host_clip(inner);
    for (element, reuse, child_rect) in [
        (left, reuse_left, left_rect),
        (center, reuse_center, center_rect),
        (right, reuse_right, right_rect),
    ] {
        let child_id = reconcile_element(
            ctx,
            ElementReconcile {
                reuse,
                parent: Some(id),
                el: element,
                rect: child_rect,
            },
        );
        new_children.push(child_id);
    }
    ctx.overlay_state.local_host_bounds = prev_local_host_bounds;

    ctx.tree.node_mut(id).children = new_children;
    id
}
