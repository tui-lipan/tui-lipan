use super::*;
use crate::widgets::ScrollMetrics;

// ── Scroll-wheel handler ────────────────────────────────────────────────────

enum TextAreaScrollPlan {
    Vertical {
        next: usize,
        metrics: ScrollMetrics,
        offset_changed: bool,
    },
    Horizontal {
        next: usize,
        offset_changed: bool,
    },
}

fn plan_scroll(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
    parent_integrated_v_edge: bool,
) -> Option<TextAreaScrollPlan> {
    let node = tree.node(id);
    let rect = node.rect;
    let NodeKind::TextArea(ta) = &node.kind else {
        return None;
    };

    if !ta.scroll_wheel || ta.disabled {
        return None;
    }

    let inner = rect.inner(ta.border, ta.padding);
    let line_target_cancel_pending =
        ta.scroll_to_line.is_some() && ta.cancelled_scroll_to_line != ta.scroll_to_line;

    match action {
        crate::widgets::internal::ScrollAction::LineUp(_)
        | crate::widgets::internal::ScrollAction::LineDown(_)
        | crate::widgets::internal::ScrollAction::Home
        | crate::widgets::internal::ScrollAction::End => {
            let visible = ta.geometry.content_viewport_h(false) as usize;
            let metrics = scroll_metrics(ta.visual_lines_count, visible, ta.scroll_offset);
            let next = apply_scroll_action(ta.scroll_offset, metrics, action);
            let offset_changed = next != ta.scroll_offset;
            (offset_changed || line_target_cancel_pending).then_some(TextAreaScrollPlan::Vertical {
                next,
                metrics,
                offset_changed,
            })
        }
        crate::widgets::internal::ScrollAction::LineLeft(_)
        | crate::widgets::internal::ScrollAction::LineRight(_) => {
            let gutter_width = text_area_total_gutter_width(
                ta.geometry.total_logical_lines,
                ta.line_numbers,
                ta.min_line_number_width,
                ta.gutter_col_width,
                ta.gutter_gap,
            ) as usize;

            let v_scrollbar_over_border = ta.scrollbar
                && matches!(ta.scrollbar_variant, ScrollbarVariant::Integrated)
                && (ta.border || parent_integrated_v_edge);
            let scrollbar_cols = if ta.scrollbar && !v_scrollbar_over_border {
                1u16.saturating_add(ta.scrollbar_gap)
            } else {
                0
            };

            let content_width = inner
                .w
                .saturating_sub(gutter_width as u16)
                .saturating_sub(scrollbar_cols)
                .saturating_sub(text_area_cursor_reserve(ta.wrap, ta.read_only))
                as usize;

            if content_width == 0 {
                return None;
            }

            let metrics = scroll_metrics(ta.max_line_width, content_width, ta.h_scroll_offset);
            let next = apply_scroll_action(ta.h_scroll_offset, metrics, action);
            let offset_changed = next != ta.h_scroll_offset;
            (offset_changed || line_target_cancel_pending).then_some(
                TextAreaScrollPlan::Horizontal {
                    next,
                    offset_changed,
                },
            )
        }
    }
}

/// Whether `handle_scroll` would consume `action` for this TextArea node.
pub(crate) fn can_scroll(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
    parent_integrated_v_edge: bool,
) -> bool {
    plan_scroll(tree, id, action, parent_integrated_v_edge).is_some()
}

/// Handle scroll-wheel events for a TextArea node.
///
/// `parent_integrated_v_edge` is pre-computed by the scroll dispatch loop so that
/// the integrated-scrollbar width calculation does not require re-borrowing
/// the tree.
pub(crate) fn handle_scroll(
    tree: &mut NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
    parent_integrated_v_edge: bool,
) -> bool {
    let Some(plan) = plan_scroll(tree, id, action, parent_integrated_v_edge) else {
        return false;
    };
    let NodeKind::TextArea(ta) = &mut tree.node_mut(id).kind else {
        return false;
    };

    match plan {
        TextAreaScrollPlan::Vertical {
            next,
            metrics,
            offset_changed,
        } => {
            ta.scroll_offset = next;
            ta.scroll_override = Some(next);
            ta.smooth_scroll.cancel_at(next);
            ta.cancelled_scroll_to_line = ta.scroll_to_line;

            if offset_changed {
                emit_scroll(ta, metrics);
                emit_scroll_editor_state_change(ta);
            }
            true
        }
        TextAreaScrollPlan::Horizontal {
            next,
            offset_changed,
        } => {
            if offset_changed {
                ta.h_scroll_offset = next;
                ta.h_scroll_override = Some(next);
                emit_scroll_editor_state_change(ta);
            }
            ta.smooth_scroll.cancel_at(ta.scroll_offset);
            ta.cancelled_scroll_to_line = ta.scroll_to_line;
            true
        }
    }
}

/// Tell the app which row is now at the top.
pub(super) fn emit_scroll(ta: &crate::widgets::internal::TextAreaNode, metrics: ScrollMetrics) {
    if let Some(cb) = ta.on_scroll_to.as_ref() {
        cb.emit(ta.scroll_offset);
    } else if let Some(cb) = ta.on_scroll.as_ref() {
        cb.emit(ScrollEvent {
            offset: ta.scroll_offset,
            metrics,
            source_line: ta.visual_cache.source_line_at(ta.scroll_offset),
        });
    }
}

// ── Private helpers ─────────────────────────────────────────────────────────

fn emit_scroll_editor_state_change(ta: &crate::widgets::internal::TextAreaNode) {
    let Some(cb) = ta.on_editor_state_change.as_ref() else {
        return;
    };
    cb.emit(crate::widgets::TextAreaStateChangeEvent {
        reason: crate::widgets::TextAreaStateChangeReason::Scroll,
        value: ta.value.clone(),
        cursor: ta.cursor,
        anchor: ta.anchor,
        edit: None,
        vim_mode: None,
    });
}

pub(super) fn cancel_text_area_smooth_scroll(tree: &mut NodeTree, id: NodeId) {
    if let NodeKind::TextArea(ta) = &mut tree.node_mut(id).kind {
        ta.smooth_scroll.cancel_at(ta.scroll_offset);
        ta.cancelled_scroll_to_line = ta.scroll_to_line;
    }
}
