//! Shared border-label layout, hit-testing, and hover targeting for [`Frame`](super::Frame).
//!
//! Both the renderer and mouse hit/hover routing call into this module so label hitboxes,
//! truncation, alignment, padding, tab sharing, compact frames, and joined borders can never
//! diverge from what is drawn.

use crate::callback::Callback;
use crate::core::event::MouseEvent;
use crate::style::{Padding, Rect, Style};
use crate::utils::text;
use unicode_width::UnicodeWidthStr;

use super::{BorderLabels, FrameGeometry, FrameLabel, FrameNode, TabEdge, compute_frame_geometry};

/// Which border edge a label belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameLabelEdge {
    Header,
    Footer,
}

/// Which alignment slot within a border row a label occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameLabelSlot {
    Left,
    Center,
    Right,
}

/// Identifies a specific interactive border label or pushed segment within a [`FrameNode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameLabelTarget {
    pub edge: FrameLabelEdge,
    pub slot: FrameLabelSlot,
    /// `Some(idx)` for an interactive entry in `FrameLabel::segments`; `None` for the whole label.
    pub segment: Option<usize>,
}

/// Horizontal alignment inside a border-label slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LabelAlignment {
    Left,
    Center,
    Right,
}

/// One laid-out piece of a border label slot in root column coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaidOutLabelPiece {
    /// Leading or trailing border-label padding (`fill_char` repeated `width` times).
    Padding { x: i32, width: usize },
    /// A content span (possibly truncated to `byte_end`) from `label.content.spans[span_idx]`.
    Span {
        span_idx: usize,
        byte_end: usize,
        x: i32,
        width: usize,
    },
    /// Trailing ellipsis `"…"` emitted when the slot exceeded its width budget.
    ///
    /// `span_idx` names the last content span drawn before the ellipsis, or `None` when
    /// truncation happened inside padding.
    Ellipsis { span_idx: Option<usize>, x: i32 },
}

/// One laid-out border label slot on a specific border row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaidOutLabelSlot {
    pub edge: FrameLabelEdge,
    pub slot: FrameLabelSlot,
    pub y: i32,
    pub x: i32,
    pub budget: usize,
    pub alignment: LabelAlignment,
    pub pieces: Vec<LaidOutLabelPiece>,
}

/// Layout result for a border row shared between labels and a tab strip.
#[derive(Clone, Debug)]
pub(crate) struct LaidOutTabsRow {
    pub left: Option<LaidOutLabelSlot>,
    pub right: Option<LaidOutLabelSlot>,
    pub left_separator_x: Option<i32>,
    pub right_separator_x: Option<i32>,
    pub tabs_x: i32,
    pub tabs_budget: usize,
}

fn slot_natural_width(label: Option<&FrameLabel>, padding: Padding) -> usize {
    label
        .filter(|label| !label.content.is_empty())
        .map(|label| {
            label
                .content
                .width()
                .saturating_add(padding.left as usize)
                .saturating_add(padding.right as usize)
        })
        .unwrap_or(0)
}

/// Lay out a single non-empty label slot, mirroring `truncate_spans` and `render_line_clipped`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_label_slot(
    edge: FrameLabelEdge,
    slot: FrameLabelSlot,
    label: &FrameLabel,
    padding: Padding,
    slot_x: i32,
    y: i32,
    budget: usize,
    alignment: LabelAlignment,
) -> LaidOutLabelSlot {
    let mut result = LaidOutLabelSlot {
        edge,
        slot,
        y,
        x: slot_x,
        budget,
        alignment,
        pieces: Vec::new(),
    };
    if budget == 0 || label.content.is_empty() {
        return result;
    }

    let pad_l = padding.left as usize;
    let pad_r = padding.right as usize;
    let content_w = label.content.width();
    let total_w = pad_l.saturating_add(content_w).saturating_add(pad_r);

    let (mut pieces, actual_w) = if total_w <= budget {
        layout_untruncated_pieces(label, pad_l, pad_r)
    } else {
        layout_truncated_pieces(label, pad_l, pad_r, budget)
    };

    let offset = match alignment {
        LabelAlignment::Left => 0,
        LabelAlignment::Center => budget.saturating_sub(actual_w) / 2,
        LabelAlignment::Right => budget.saturating_sub(actual_w),
    };
    let base_x = slot_x.saturating_add(offset as i32);
    for piece in &mut pieces {
        match piece {
            LaidOutLabelPiece::Padding { x, .. }
            | LaidOutLabelPiece::Span { x, .. }
            | LaidOutLabelPiece::Ellipsis { x, .. } => {
                *x = x.saturating_add(base_x);
            }
        }
    }

    result.pieces = pieces;
    result
}

fn layout_untruncated_pieces(
    label: &FrameLabel,
    pad_l: usize,
    pad_r: usize,
) -> (Vec<LaidOutLabelPiece>, usize) {
    let mut pieces = Vec::with_capacity(label.content.spans.len() + 2);
    let mut cur_x = 0usize;
    if pad_l > 0 {
        pieces.push(LaidOutLabelPiece::Padding {
            x: cur_x as i32,
            width: pad_l,
        });
        cur_x = cur_x.saturating_add(pad_l);
    }
    for (span_idx, span) in label.content.spans.iter().enumerate() {
        let w = UnicodeWidthStr::width(span.content.as_ref());
        if !span.content.is_empty() {
            pieces.push(LaidOutLabelPiece::Span {
                span_idx,
                byte_end: span.content.len(),
                x: cur_x as i32,
                width: w,
            });
            cur_x = cur_x.saturating_add(w);
        }
    }
    if pad_r > 0 {
        pieces.push(LaidOutLabelPiece::Padding {
            x: cur_x as i32,
            width: pad_r,
        });
        cur_x = cur_x.saturating_add(pad_r);
    }
    (pieces, cur_x)
}

fn layout_truncated_pieces(
    label: &FrameLabel,
    pad_l: usize,
    pad_r: usize,
    budget: usize,
) -> (Vec<LaidOutLabelPiece>, usize) {
    let ell_w = UnicodeWidthStr::width("…");
    let target_w = budget.saturating_sub(ell_w);
    let mut pieces = Vec::with_capacity(label.content.spans.len() + 3);
    let mut used = 0usize;
    let mut last_span_idx = None;
    let mut stopped = false;

    if pad_l > 0 && used < target_w {
        let keep = pad_l.min(target_w - used);
        if keep > 0 {
            pieces.push(LaidOutLabelPiece::Padding {
                x: used as i32,
                width: keep,
            });
            used = used.saturating_add(keep);
            last_span_idx = None;
        }
        if keep < pad_l {
            stopped = true;
        }
    }

    if !stopped {
        for (span_idx, span) in label.content.spans.iter().enumerate() {
            if used >= target_w {
                stopped = true;
                break;
            }
            let content = span.content.as_ref();
            let w = UnicodeWidthStr::width(content);
            if used.saturating_add(w) <= target_w {
                pieces.push(LaidOutLabelPiece::Span {
                    span_idx,
                    byte_end: content.len(),
                    x: used as i32,
                    width: w,
                });
                used = used.saturating_add(w);
                last_span_idx = Some(span_idx);
            } else {
                let avail = target_w - used;
                let byte_end = text::end_at_width(content, 0, avail);
                let sub_w = UnicodeWidthStr::width(&content[..byte_end]);
                pieces.push(LaidOutLabelPiece::Span {
                    span_idx,
                    byte_end,
                    x: used as i32,
                    width: sub_w,
                });
                used = used.saturating_add(sub_w);
                last_span_idx = Some(span_idx);
                stopped = true;
                break;
            }
        }
    }

    if !stopped && pad_r > 0 && used < target_w {
        let keep = pad_r.min(target_w - used);
        if keep > 0 {
            pieces.push(LaidOutLabelPiece::Padding {
                x: used as i32,
                width: keep,
            });
            used = used.saturating_add(keep);
            last_span_idx = None;
        }
    }

    pieces.push(LaidOutLabelPiece::Ellipsis {
        span_idx: last_span_idx,
        x: used as i32,
    });
    (pieces, used.saturating_add(ell_w))
}

/// Lay out a plain border-label row (left, center, right) with no tab strip.
pub(crate) fn layout_plain_label_row(
    edge: FrameLabelEdge,
    labels: &BorderLabels,
    x: i32,
    y: i32,
    width: i32,
) -> Vec<LaidOutLabelSlot> {
    if width <= 0 || !labels.has_labels() {
        return Vec::new();
    }

    let left = labels.left.as_ref().filter(|l| !l.content.is_empty());
    let center = labels.center.as_ref().filter(|l| !l.content.is_empty());
    let right = labels.right.as_ref().filter(|l| !l.content.is_empty());

    let left_w = slot_natural_width(left, labels.padding);
    let right_w = slot_natural_width(right, labels.padding);
    let available = width as usize;

    let (left_budget, right_budget) = if left.is_some() && right.is_some() {
        if left_w.saturating_add(right_w) <= available {
            (left_w, right_w)
        } else {
            let left_budget = available.div_ceil(2);
            (left_budget, available.saturating_sub(left_budget))
        }
    } else {
        (
            left_w.min(available),
            right_w.min(available.saturating_sub(left_w.min(available))),
        )
    };
    let center_budget = available.saturating_sub(left_budget.saturating_add(right_budget));

    let mut slots = Vec::with_capacity(3);
    if let Some(label) = left {
        slots.push(layout_label_slot(
            edge,
            FrameLabelSlot::Left,
            label,
            labels.padding,
            x,
            y,
            left_budget,
            LabelAlignment::Left,
        ));
    }
    if let Some(label) = center {
        slots.push(layout_label_slot(
            edge,
            FrameLabelSlot::Center,
            label,
            labels.padding,
            x.saturating_add(left_budget as i32),
            y,
            center_budget,
            LabelAlignment::Center,
        ));
    }
    if let Some(label) = right {
        slots.push(layout_label_slot(
            edge,
            FrameLabelSlot::Right,
            label,
            labels.padding,
            x.saturating_add(width).saturating_sub(right_budget as i32),
            y,
            right_budget,
            LabelAlignment::Right,
        ));
    }
    slots
}

/// Lay out a border row that shares space between `left`/`right` labels and a tab strip.
pub(crate) fn layout_tabs_label_row(
    edge: FrameLabelEdge,
    labels: &BorderLabels,
    x: i32,
    y: i32,
    width: i32,
) -> LaidOutTabsRow {
    let available = width.max(0) as usize;
    let left = labels.left.as_ref().filter(|l| !l.content.is_empty());
    let right = labels.right.as_ref().filter(|l| !l.content.is_empty());

    let left_w = slot_natural_width(left, labels.padding);
    let right_w = slot_natural_width(right, labels.padding);
    let left_separator = left.is_some() && labels.padding.right == 0;
    let right_separator = right.is_some() && labels.padding.left == 0;
    let separator_count = usize::from(left_separator) + usize::from(right_separator);
    let label_budget = available.saturating_sub(separator_count);
    let left_budget = left_w.min(label_budget);
    let right_budget = right_w.min(label_budget.saturating_sub(left_budget));
    let tabs_budget = label_budget.saturating_sub(left_budget.saturating_add(right_budget));

    let left_slot = left.map(|label| {
        layout_label_slot(
            edge,
            FrameLabelSlot::Left,
            label,
            labels.padding,
            x,
            y,
            left_budget,
            LabelAlignment::Left,
        )
    });
    let left_separator_x = left_separator.then(|| x.saturating_add(left_budget as i32));
    let tabs_x = x
        .saturating_add(left_budget as i32)
        .saturating_add(i32::from(left_separator));

    let right_x = x.saturating_add(width).saturating_sub(right_budget as i32);
    let right_separator_x = right_separator.then(|| right_x.saturating_sub(1));
    let right_slot = right.map(|label| {
        layout_label_slot(
            edge,
            FrameLabelSlot::Right,
            label,
            labels.padding,
            right_x,
            y,
            right_budget,
            LabelAlignment::Right,
        )
    });

    LaidOutTabsRow {
        left: left_slot,
        right: right_slot,
        left_separator_x,
        right_separator_x,
        tabs_x,
        tabs_budget,
    }
}

/// Rendered horizontal span of a frame's border tab strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaidOutFrameTabStrip {
    pub x: i32,
    pub y: i32,
    pub width: usize,
}

/// All visible border chrome (labels in paint order plus the optional border tab strip).
pub(crate) struct LaidOutFrameChrome {
    pub labels: Vec<LaidOutLabelSlot>,
    pub tab_strip: Option<LaidOutFrameTabStrip>,
}

fn draws_tabs(props: &FrameNode) -> bool {
    if props.tab_titles.is_empty() {
        return false;
    }
    !(props.has_header && matches!(props.tab_edge, TabEdge::Top))
}

/// Lay out every visible border-label slot and border tab strip for `props` in paint order.
pub(crate) fn layout_frame_chrome(
    props: &FrameNode,
    geometry: &FrameGeometry,
) -> LaidOutFrameChrome {
    let mut labels = Vec::new();
    let mut tab_strip = None;
    if props.border {
        let rect = geometry.frame_rect;
        if rect.w == 0 || rect.h == 0 {
            return LaidOutFrameChrome { labels, tab_strip };
        }
        if props.compact || rect.h == 1 || (props.collapsible && rect.h < 3) {
            tab_strip = layout_compact_frame_chrome(props, rect, &mut labels);
            return LaidOutFrameChrome { labels, tab_strip };
        }

        let mut left = rect.x as i32;
        let mut top = rect.y as i32;
        if props.join_frame {
            if geometry.join_overlap.left {
                left = left.saturating_sub(1);
            }
            if geometry.join_overlap.top {
                top = top.saturating_sub(1);
            }
        }
        let right = rect.x as i32 + rect.w as i32 - 1;
        let bottom = rect.y as i32 + rect.h as i32 - 1;
        let line_x = left + 1;
        let line_width = right.saturating_sub(left).saturating_sub(1);
        let has_tabs = draws_tabs(props);

        let push_row = |edge: FrameLabelEdge,
                        group: &BorderLabels,
                        y: i32,
                        with_tabs: bool,
                        out: &mut Vec<LaidOutLabelSlot>,
                        out_tabs: &mut Option<LaidOutFrameTabStrip>| {
            if with_tabs {
                let row = layout_tabs_label_row(edge, group, line_x, y, line_width);
                if let Some(slot) = row.left {
                    out.push(slot);
                }
                if let Some(slot) = row.right {
                    out.push(slot);
                }
                if row.tabs_budget > 0 {
                    *out_tabs = Some(LaidOutFrameTabStrip {
                        x: row.tabs_x,
                        y,
                        width: row.tabs_budget,
                    });
                }
            } else {
                out.extend(layout_plain_label_row(edge, group, line_x, y, line_width));
            }
        };

        // Match `render_border_frame` paint order: tabs edge first, then plain edge.
        match props.tab_edge {
            TabEdge::Top => {
                push_row(
                    FrameLabelEdge::Header,
                    &props.header,
                    top,
                    has_tabs,
                    &mut labels,
                    &mut tab_strip,
                );
                push_row(
                    FrameLabelEdge::Footer,
                    &props.footer,
                    bottom,
                    false,
                    &mut labels,
                    &mut tab_strip,
                );
            }
            TabEdge::Bottom => {
                push_row(
                    FrameLabelEdge::Footer,
                    &props.footer,
                    bottom,
                    has_tabs,
                    &mut labels,
                    &mut tab_strip,
                );
                push_row(
                    FrameLabelEdge::Header,
                    &props.header,
                    top,
                    false,
                    &mut labels,
                    &mut tab_strip,
                );
            }
        }
    } else {
        if let Some(header_rect) = geometry.header_labels_rect {
            labels.extend(layout_plain_label_row(
                FrameLabelEdge::Header,
                &props.header,
                header_rect.x as i32,
                header_rect.y as i32,
                header_rect.w as i32,
            ));
        }
        if let Some(footer_rect) = geometry.footer_rect {
            labels.extend(layout_plain_label_row(
                FrameLabelEdge::Footer,
                &props.footer,
                footer_rect.x as i32,
                footer_rect.y as i32,
                footer_rect.w as i32,
            ));
        }
    }
    LaidOutFrameChrome { labels, tab_strip }
}

/// Lay out every visible border-label slot for `props` in paint order.
pub(crate) fn layout_frame_labels(
    props: &FrameNode,
    geometry: &FrameGeometry,
) -> Vec<LaidOutLabelSlot> {
    layout_frame_chrome(props, geometry).labels
}

fn layout_compact_frame_chrome(
    props: &FrameNode,
    rect: Rect,
    out: &mut Vec<LaidOutLabelSlot>,
) -> Option<LaidOutFrameTabStrip> {
    let cap_left = usize::from(rect.w > 0);
    let cap_right = usize::from(rect.w > 1);
    let label_x = rect.x as i32 + cap_left as i32;
    let label_y = rect.y as i32;
    let label_width = rect.w as i32 - cap_left as i32 - cap_right as i32;

    let has_tabs = draws_tabs(props);
    let mut tab_strip = None;
    if has_tabs {
        let row = layout_tabs_label_row(
            FrameLabelEdge::Header,
            &props.header,
            label_x,
            label_y,
            label_width,
        );
        if let Some(slot) = row.left {
            out.push(slot);
        }
        if let Some(slot) = row.right {
            out.push(slot);
        }
        if row.tabs_budget > 0 {
            tab_strip = Some(LaidOutFrameTabStrip {
                x: row.tabs_x,
                y: label_y,
                width: row.tabs_budget,
            });
        }
    } else if props.header.has_labels() {
        out.extend(layout_plain_label_row(
            FrameLabelEdge::Header,
            &props.header,
            label_x,
            label_y,
            label_width,
        ));
    } else {
        out.extend(layout_plain_label_row(
            FrameLabelEdge::Footer,
            &props.footer,
            label_x,
            label_y,
            label_width,
        ));
    }

    if (has_tabs || props.header.has_labels())
        && props.header.right.is_none()
        && props.footer.has_labels()
    {
        let mut footer_right = (*props.footer).clone();
        footer_right.left = None;
        footer_right.center = None;
        out.extend(layout_plain_label_row(
            FrameLabelEdge::Footer,
            &footer_right,
            label_x,
            label_y,
            label_width,
        ));
    }
    tab_strip
}

fn label_for_slot(
    props: &FrameNode,
    edge: FrameLabelEdge,
    slot: FrameLabelSlot,
) -> Option<&FrameLabel> {
    let group = match edge {
        FrameLabelEdge::Header => &props.header,
        FrameLabelEdge::Footer => &props.footer,
    };
    match slot {
        FrameLabelSlot::Left => group.left.as_ref(),
        FrameLabelSlot::Center => group.center.as_ref(),
        FrameLabelSlot::Right => group.right.as_ref(),
    }
}

fn piece_contains_x(piece: &LaidOutLabelPiece, xi: i32) -> bool {
    match *piece {
        LaidOutLabelPiece::Padding { x, width } | LaidOutLabelPiece::Span { x, width, .. } => {
            width > 0 && xi >= x && xi < x.saturating_add(width as i32)
        }
        LaidOutLabelPiece::Ellipsis { x, .. } => xi == x,
    }
}

fn any_label_paints_cell(slots: &[LaidOutLabelSlot], x: i16, y: i16) -> bool {
    let xi = x as i32;
    let yi = y as i32;
    slots
        .iter()
        .any(|slot| slot.y == yi && slot.pieces.iter().any(|p| piece_contains_x(p, xi)))
}

fn content_span_at(
    slots: &[LaidOutLabelSlot],
    x: i16,
    y: i16,
) -> Option<(FrameLabelEdge, FrameLabelSlot, usize)> {
    let xi = x as i32;
    let yi = y as i32;
    for slot in slots.iter().rev() {
        if slot.y != yi {
            continue;
        }
        for piece in &slot.pieces {
            if !piece_contains_x(piece, xi) {
                continue;
            }
            return match *piece {
                LaidOutLabelPiece::Span { span_idx, .. } => Some((slot.edge, slot.slot, span_idx)),
                LaidOutLabelPiece::Ellipsis {
                    span_idx: Some(span_idx),
                    ..
                } => Some((slot.edge, slot.slot, span_idx)),
                LaidOutLabelPiece::Padding { .. }
                | LaidOutLabelPiece::Ellipsis { span_idx: None, .. } => None,
            };
        }
    }
    None
}

/// Resolve the visible border tab index at `(x, y)` for `props`.
///
/// Uses the same frame geometry and border-chrome layout as rendering, and treats any cell
/// painted by a visible border label (including a compact frame's overlaid `footer.right`)
/// as occluded so visible labels and tabs are mutually exclusive hit targets.
pub(crate) fn frame_border_tab_at(props: &FrameNode, rect: Rect, x: i16, y: i16) -> Option<usize> {
    if !props.has_border() || !draws_tabs(props) {
        return None;
    }
    let geometry = compute_frame_geometry(props, rect, props.join_overlap, true);
    let chrome = layout_frame_chrome(props, &geometry);
    let strip = chrome.tab_strip?;
    let xi = x as i32;
    let yi = y as i32;
    if yi != strip.y || xi < strip.x || xi >= strip.x.saturating_add(strip.width as i32) {
        return None;
    }
    if any_label_paints_cell(&chrome.labels, x, y) {
        return None;
    }
    let col = xi.saturating_sub(strip.x) as usize;
    let active = props
        .active_tab
        .min(props.tab_titles.len().saturating_sub(1));
    crate::widgets::VStack::border_index_at_col(&props.tab_titles, active, props.tab_variant, col)
}

/// The border tab strip of `props` and the visible cells of each tab in it.
pub(crate) fn frame_border_tabs(props: &FrameNode, rect: Rect) -> Option<(Rect, Vec<Rect>)> {
    if !props.has_border() || !draws_tabs(props) {
        return None;
    }
    let geometry = compute_frame_geometry(props, rect, props.join_overlap, true);
    let strip = layout_frame_chrome(props, &geometry).tab_strip?;
    let strip = Rect {
        x: i16::try_from(strip.x).ok()?,
        y: i16::try_from(strip.y).ok()?,
        w: u16::try_from(strip.width).unwrap_or(u16::MAX),
        h: 1,
    };
    let active = props
        .active_tab
        .min(props.tab_titles.len().saturating_sub(1));
    let tabs = crate::widgets::VStack::border_tab_rects(
        strip,
        &props.tab_titles,
        active,
        props.tab_variant,
    );
    Some((strip, tabs))
}

/// Resolve the clickable border-label target and callback at `(x, y)` for `props`.
pub(crate) fn frame_label_click_at(
    props: &FrameNode,
    rect: Rect,
    x: i16,
    y: i16,
) -> Option<(FrameLabelTarget, Callback<MouseEvent>)> {
    if !props.has_clickable_labels() {
        return None;
    }
    let geometry = compute_frame_geometry(props, rect, props.join_overlap, true);
    let slots = layout_frame_labels(props, &geometry);
    let (edge, slot, span_idx) = content_span_at(&slots, x, y)?;
    let label = label_for_slot(props, edge, slot)?;

    for (seg_idx, seg) in label.segments.iter().enumerate().rev() {
        if seg.span_range.contains(&span_idx)
            && let Some(cb) = &seg.on_click
        {
            return Some((
                FrameLabelTarget {
                    edge,
                    slot,
                    segment: Some(seg_idx),
                },
                cb.clone(),
            ));
        }
    }
    label.on_click.clone().map(|cb| {
        (
            FrameLabelTarget {
                edge,
                slot,
                segment: None,
            },
            cb,
        )
    })
}

/// Resolve the hovered interactive border-label target at `(x, y)` given a precomputed `geometry`.
pub(crate) fn frame_label_hover_target_in_geometry(
    props: &FrameNode,
    geometry: &FrameGeometry,
    x: i16,
    y: i16,
) -> Option<FrameLabelTarget> {
    if !props.has_interactive_labels() {
        return None;
    }
    let slots = layout_frame_labels(props, geometry);
    let (edge, slot, span_idx) = content_span_at(&slots, x, y)?;
    let label = label_for_slot(props, edge, slot)?;

    for (seg_idx, seg) in label.segments.iter().enumerate().rev() {
        if seg.span_range.contains(&span_idx) && seg.is_interactive() {
            return Some(FrameLabelTarget {
                edge,
                slot,
                segment: Some(seg_idx),
            });
        }
    }
    label.is_self_interactive().then_some(FrameLabelTarget {
        edge,
        slot,
        segment: None,
    })
}

/// Resolve the hovered interactive border-label target at `(x, y)` for `props` at `rect`.
pub(crate) fn frame_label_hover_target_at(
    props: &FrameNode,
    rect: Rect,
    x: i16,
    y: i16,
) -> Option<FrameLabelTarget> {
    if !props.has_interactive_labels() {
        return None;
    }
    let geometry = compute_frame_geometry(props, rect, props.join_overlap, true);
    frame_label_hover_target_in_geometry(props, &geometry, x, y)
}

/// Resolve the hovered border-label target only when hovering it changes paint (`hover_style`).
pub(crate) fn frame_label_hover_paint_target_at(
    props: &FrameNode,
    rect: Rect,
    x: i16,
    y: i16,
) -> Option<FrameLabelTarget> {
    if !props.has_hoverable_labels() {
        return None;
    }
    let target = frame_label_hover_target_at(props, rect, x, y)?;
    let label = label_for_slot(props, target.edge, target.slot)?;
    let paints = label.hover_style.is_some_and(|s| !s.is_empty())
        || target.segment.is_some_and(|seg_idx| {
            label.segments.get(seg_idx).is_some_and(|target_seg| {
                label.segments[..=seg_idx].iter().any(|seg| {
                    seg.span_range.start <= target_seg.span_range.start
                        && seg.span_range.end >= target_seg.span_range.end
                        && seg.hover_style.is_some_and(|s| !s.is_empty())
                })
            })
        });
    paints.then_some(target)
}

/// Resolve the final style for a single content span within `label`, including group, label,
/// segment, focus, span, and hover styles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_label_span_style(
    block_style: Style,
    group: &BorderLabels,
    label: &FrameLabel,
    edge: FrameLabelEdge,
    slot: FrameLabelSlot,
    span_idx: usize,
    active: bool,
    hovered_target: Option<FrameLabelTarget>,
) -> Style {
    let mut style = block_style.patch(group.style);
    if let Some(label_style) = label.style {
        style = style.patch(label_style);
    }
    for seg in &label.segments {
        if seg.span_range.contains(&span_idx)
            && let Some(seg_style) = seg.style
        {
            style = style.patch(seg_style);
        }
    }
    if active {
        if let Some(focus_style) = group.focus_style {
            style = style.patch(focus_style);
        }
        if let Some(focus_style) = label.focus_style {
            style = style.patch(focus_style);
        }
        for seg in &label.segments {
            if seg.span_range.contains(&span_idx)
                && let Some(seg_focus) = seg.focus_style
            {
                style = style.patch(seg_focus);
            }
        }
    }
    if let Some(span) = label.content.spans.get(span_idx) {
        style = style.patch(span.style);
    }
    if let Some(target) = hovered_target
        && target.edge == edge
        && target.slot == slot
    {
        if let Some(label_hover) = label.hover_style {
            style = style.patch(label_hover);
        }
        if let Some(seg_idx) = target.segment
            && let Some(target_seg) = label.segments.get(seg_idx)
        {
            for seg in &label.segments[..=seg_idx] {
                if seg.span_range.start <= target_seg.span_range.start
                    && seg.span_range.end >= target_seg.span_range.end
                    && seg.span_range.contains(&span_idx)
                    && let Some(seg_hover) = seg.hover_style
                {
                    style = style.patch(seg_hover);
                }
            }
        }
    }
    style
}
