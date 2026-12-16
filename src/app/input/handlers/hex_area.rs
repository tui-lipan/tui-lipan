//! HexArea keyboard and scroll-wheel handlers.

use crate::app::input::handlers::KeyCtx;
use crate::app::input::keymap::Action;
use crate::app::interaction_state::HexPendingEdit;
use crate::callback::KeyHandler;
use crate::core::event::{KeyCode, KeyEvent};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::widgets::internal::apply_scroll_action;
use crate::widgets::{
    HexAreaChangeEvent, HexAreaCursorEvent, HexAreaEditEvent, HexAreaEditKind, ScrollEvent,
    ScrollMetrics,
};

/// Handle keyboard input for a focused HexArea node.
pub(crate) fn handle_key(
    tree: &mut NodeTree,
    id: NodeId,
    key: KeyEvent,
    ctx: &mut KeyCtx<'_>,
) -> bool {
    let handle_key = |handler: &KeyHandler| -> bool { handler.handle(key) };

    // ── 1. Immutable borrow: read node state and clone callbacks ────────
    let NodeKind::HexArea(node) = &tree.node(id).kind else {
        return false;
    };

    let mut handled = false;
    let len = node.bytes.len();
    let step = node.bytes_per_row.max(1) as usize;
    let old_cursor = if len == 0 {
        0
    } else {
        node.cursor.min(len.saturating_sub(1))
    };
    let mut next_cursor = old_cursor;
    let mut next_anchor = node.anchor;
    let on_cursor_change = node.on_cursor_change.clone();
    let on_change = node.on_change.clone();
    let on_edit = node.on_edit.clone();
    let on_scroll = node.on_scroll.clone();
    let on_key = node.on_key.clone();

    // ── 2. Read rect for page calculation ───────────────────────────────
    let page_rows = tree.node(id).rect.inner(node.border, node.padding).h.max(1) as usize;
    let page_step = page_rows.saturating_mul(step).max(1);

    let disabled = node.disabled;
    let scroll_offset = node.scroll_offset;
    let node_anchor = node.anchor;

    // ── 3. Get pending_edit from ctx ────────────────────────────────────
    let mut pending_edit = node
        .pending_high_nibble
        .and_then(|_| ctx.hex_pending_edit.get(&id).copied());

    // ── 4. Process key ──────────────────────────────────────────────────
    if !disabled {
        let mut moved = false;
        if len > 0 {
            match key.code {
                KeyCode::Left => {
                    next_cursor = next_cursor.saturating_sub(1);
                    moved = true;
                }
                KeyCode::Right => {
                    next_cursor = (next_cursor + 1).min(len.saturating_sub(1));
                    moved = true;
                }
                KeyCode::Up => {
                    next_cursor = next_cursor.saturating_sub(step);
                    moved = true;
                }
                KeyCode::Down => {
                    next_cursor = (next_cursor + step).min(len.saturating_sub(1));
                    moved = true;
                }
                KeyCode::PageUp => {
                    next_cursor = next_cursor.saturating_sub(page_step);
                    moved = true;
                }
                KeyCode::PageDown => {
                    next_cursor = (next_cursor + page_step).min(len.saturating_sub(1));
                    moved = true;
                }
                KeyCode::Home => {
                    next_cursor = (next_cursor / step).saturating_mul(step);
                    moved = true;
                }
                KeyCode::End => {
                    let row_start = (next_cursor / step).saturating_mul(step);
                    next_cursor = row_start
                        .saturating_add(step.saturating_sub(1))
                        .min(len.saturating_sub(1));
                    moved = true;
                }
                _ => {}
            }
        }

        if moved {
            pending_edit = None;

            if key.mods.shift && !key.mods.ctrl && !key.mods.alt && !key.mods.super_key {
                next_anchor = next_anchor.or(Some(old_cursor));
            } else {
                next_anchor = None;
            }

            if (next_cursor != old_cursor || next_anchor != node_anchor)
                && let Some(cb) = on_cursor_change.as_ref()
            {
                cb.emit(HexAreaCursorEvent {
                    cursor: next_cursor,
                    anchor: next_anchor,
                });
            }

            if let Some(cb) = on_scroll.as_ref() {
                emit_hex_scroll_for_cursor(
                    cb,
                    len,
                    step,
                    page_rows,
                    scroll_offset,
                    old_cursor,
                    next_cursor,
                );
            }

            handled = true;
        } else if node.editable() {
            let history = ctx.hex_history.entry(id).or_default();
            if history.sync_from(&node.bytes, node.history_bytes, node.on_delta.is_none())
                || pending_edit.is_some_and(|p| p.index != old_cursor)
            {
                pending_edit = None;
            }

            let action = ctx.keymap.resolve_action(key);
            let delta = match action {
                Action::Undo => history.undo(),
                Action::Redo => history.redo(),
                _ => {
                    let before = HexAreaCursorEvent {
                        cursor: old_cursor,
                        anchor: node_anchor,
                    };
                    let cancel = key.code == KeyCode::Esc && pending_edit.is_some();
                    let change = key_edit(key, &node.bytes, old_cursor, &mut pending_edit);
                    handled = cancel;
                    change.map(|(edit, cursor)| {
                        history.apply_change(
                            edit,
                            before,
                            HexAreaCursorEvent {
                                cursor,
                                anchor: None,
                            },
                        )
                    })
                }
            };
            if let Some(delta) = delta {
                let replay = matches!(action, Action::Undo | Action::Redo);
                if replay {
                    pending_edit = None;
                } else if let Some(cb) = on_edit {
                    cb.emit(delta.edit);
                }
                let (cursor, anchor) = (delta.cursor, delta.anchor);
                if let Some(cb) = on_change {
                    let bytes = delta.buffer.snapshot();
                    if node.on_delta.is_none() {
                        history.accept_snapshot(bytes.clone());
                    }
                    cb.emit(HexAreaChangeEvent {
                        bytes,
                        cursor,
                        anchor,
                    });
                }
                let new_len = delta.buffer.len();
                if let Some(cb) = &node.on_delta {
                    cb.emit(delta);
                }
                if let Some(cb) = on_cursor_change
                    && (cursor != old_cursor || anchor != node_anchor)
                {
                    cb.emit(HexAreaCursorEvent { cursor, anchor });
                }
                if let Some(cb) = on_scroll {
                    emit_hex_scroll_for_cursor(
                        &cb,
                        new_len,
                        step,
                        page_rows,
                        scroll_offset,
                        old_cursor,
                        cursor,
                    );
                }
                handled = true;
            }
        }
    }

    // ── 5. Update pending_edit back to ctx ──────────────────────────────
    if let Some(edit) = pending_edit {
        ctx.hex_pending_edit.insert(id, edit);
    } else {
        ctx.hex_pending_edit.remove(&id);
    }

    // ── 6. Mutably update node's pending_high_nibble ────────────────────
    if let NodeKind::HexArea(hex_node) = &mut tree.node_mut(id).kind {
        hex_node.pending_high_nibble = pending_edit.map(|edit| edit.high_nibble);
    }

    // ── 7. Fallback to on_key ───────────────────────────────────────────
    if !handled {
        handled = on_key.as_ref().map(handle_key).unwrap_or(false);
    }

    handled
}

fn hex_scroll_target(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> Option<(usize, ScrollMetrics)> {
    let node = tree.node(id);
    let NodeKind::HexArea(hex) = &node.kind else {
        return None;
    };

    if hex.disabled || hex.on_scroll.is_none() {
        return None;
    }

    let len = hex.bytes.len();
    let step = hex.bytes_per_row.max(1) as usize;
    let total_rows = len.div_ceil(step).max(1);
    let inner = node.rect.inner(hex.border, hex.padding);
    let visible = (inner.h as usize).max(1).min(total_rows);
    let metrics = ScrollMetrics {
        len: total_rows,
        visible,
        max_offset: total_rows.saturating_sub(visible),
    };

    let current = hex.scroll_offset.unwrap_or_else(|| {
        if len == 0 {
            0
        } else {
            (hex.cursor / step).saturating_sub(visible.saturating_sub(1))
        }
    });
    let current = current.min(metrics.max_offset);
    let next = apply_scroll_action(current, metrics, action).min(metrics.max_offset);
    (next != current).then_some((next, metrics))
}

/// Whether `handle_scroll` would consume `action` for this HexArea node.
pub(crate) fn can_scroll(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> bool {
    hex_scroll_target(tree, id, action).is_some()
}

/// Handle scroll-wheel events for a HexArea node.
pub(crate) fn handle_scroll(
    tree: &mut NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> bool {
    let Some((next, metrics)) = hex_scroll_target(tree, id, action) else {
        return false;
    };
    let NodeKind::HexArea(hex) = &tree.node(id).kind else {
        return false;
    };
    let Some(cb) = hex.on_scroll.as_ref() else {
        return false;
    };
    cb.emit(ScrollEvent {
        offset: next,
        metrics,
        source_line: None,
    });
    true
}

// ── Private helpers ─────────────────────────────────────────────────────────

fn key_edit(
    key: KeyEvent,
    bytes: &crate::HexBuffer,
    cursor: usize,
    pending: &mut Option<HexPendingEdit>,
) -> Option<(HexAreaEditEvent, usize)> {
    let len = bytes.len();
    let (index, after, next) = match key.code {
        KeyCode::Esc => {
            let edit = pending.take()?;
            if bytes.get(edit.index).copied()? == edit.before_byte {
                return None;
            }
            (edit.index, Some(edit.before_byte), edit.index)
        }
        KeyCode::Insert => (cursor, Some(0), cursor),
        KeyCode::Delete if len > 0 => (cursor, None, cursor.min(len.saturating_sub(2))),
        KeyCode::Backspace if cursor > 0 => (cursor - 1, None, cursor - 1),
        _ => {
            let nibble = hex_nibble_for_key(key)?;
            let before_byte = *bytes.get(cursor)?;
            if let Some(edit) = pending.take() {
                (
                    cursor,
                    Some((edit.high_nibble << 4) | nibble),
                    (cursor + 1).min(len - 1),
                )
            } else {
                *pending = Some(HexPendingEdit {
                    index: cursor,
                    high_nibble: nibble,
                    before_byte,
                });
                (cursor, Some(nibble << 4), cursor)
            }
        }
    };
    let kind = match key.code {
        KeyCode::Insert => HexAreaEditKind::Insert,
        KeyCode::Delete | KeyCode::Backspace => HexAreaEditKind::Delete,
        _ => HexAreaEditKind::Replace,
    };
    if kind != HexAreaEditKind::Replace {
        *pending = None;
    }
    let before = if kind == HexAreaEditKind::Insert {
        None
    } else {
        bytes.get(index).copied()
    };
    Some((
        HexAreaEditEvent {
            index,
            before,
            after,
            kind,
        },
        next,
    ))
}

fn hex_nibble_for_key(key: KeyEvent) -> Option<u8> {
    if key.mods.ctrl || key.mods.alt || key.mods.super_key {
        return None;
    }

    let KeyCode::Char(ch) = key.code else {
        return None;
    };

    ch.to_digit(16).map(|digit| digit as u8)
}

fn emit_hex_scroll_for_cursor(
    cb: &crate::callback::Callback<ScrollEvent>,
    len: usize,
    bytes_per_row: usize,
    visible_rows: usize,
    controlled_offset: Option<usize>,
    old_cursor: usize,
    new_cursor: usize,
) {
    if visible_rows == 0 {
        return;
    }

    let total_rows = len.div_ceil(bytes_per_row).max(1);
    let visible = visible_rows.min(total_rows);
    let max_offset = total_rows.saturating_sub(visible);

    let old_row = old_cursor / bytes_per_row;
    let new_row = new_cursor / bytes_per_row;
    let current_offset = controlled_offset.unwrap_or_else(|| old_row.saturating_sub(visible - 1));
    // Compare against the supplied offset even when deleting the final row
    // made it unreachable. The owner must learn the new clamped value.
    let mut next_offset = current_offset.min(max_offset);
    if new_row < next_offset {
        next_offset = new_row;
    } else if new_row >= next_offset.saturating_add(visible) {
        next_offset = new_row.saturating_sub(visible.saturating_sub(1));
    }
    next_offset = next_offset.min(max_offset);

    if next_offset != current_offset {
        cb.emit(ScrollEvent {
            offset: next_offset,
            metrics: ScrollMetrics {
                len: total_rows,
                visible,
                max_offset,
            },
            source_line: None,
        });
    }
}
