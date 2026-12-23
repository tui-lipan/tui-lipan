//! The caret in text the user can read but not edit.
//!
//! It moves with the navigation keys of an editable text area, plus the page keys and `j`/`k`
//! that a `DocumentView` scrolls with. Nothing here can change the text.

use std::ops::Range;

use super::visual_nav::{VisualRows, perform_visual_row_nav, visual_line_for_cursor};
use super::*;
use crate::KeyMods;
use crate::app::input::handlers::{pan_view, scroll_view};
use crate::widgets::scroll::smart_list_offset;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Action(Action),
    Page { down: bool, select: bool },
}

impl Step {
    fn resolve(key: KeyEvent, action: Action) -> Option<Self> {
        match action {
            Action::MoveLeft
            | Action::MoveRight
            | Action::MoveUp
            | Action::MoveDown
            | Action::MoveHome
            | Action::MoveEnd
            | Action::MoveWordLeft
            | Action::MoveWordRight
            | Action::MoveVisualLineHome
            | Action::MoveVisualLineEnd
            | Action::MoveBufferHome
            | Action::MoveBufferEnd
            | Action::SelectLeft
            | Action::SelectRight
            | Action::SelectUp
            | Action::SelectDown
            | Action::SelectHome
            | Action::SelectEnd
            | Action::SelectWordLeft
            | Action::SelectWordRight
            | Action::SelectVisualLineHome
            | Action::SelectVisualLineEnd
            | Action::SelectBufferHome
            | Action::SelectBufferEnd
            | Action::SelectAll => Some(Self::Action(action)),
            Action::InsertChar('j') if key.mods == KeyMods::NONE => {
                Some(Self::Action(Action::MoveDown))
            }
            Action::InsertChar('k') if key.mods == KeyMods::NONE => {
                Some(Self::Action(Action::MoveUp))
            }
            Action::None if matches!(key.mods, KeyMods::NONE | KeyMods::SHIFT) => match key.code {
                KeyCode::PageUp | KeyCode::PageDown => Some(Self::Page {
                    down: key.code == KeyCode::PageDown,
                    select: key.mods.shift,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    fn is_vertical(self) -> bool {
        matches!(
            self,
            Self::Page { .. }
                | Self::Action(
                    Action::MoveUp | Action::MoveDown | Action::SelectUp | Action::SelectDown
                )
        )
    }

    fn is_visual_line_edge(self) -> bool {
        matches!(
            self,
            Self::Action(
                Action::MoveVisualLineHome
                    | Action::MoveVisualLineEnd
                    | Action::SelectVisualLineHome
                    | Action::SelectVisualLineEnd
            )
        )
    }

    /// Whether the step leaves from the caret itself, however far away it is. Any other step
    /// leaves from the rows on screen, so a reader who scrolled is not thrown back.
    fn starts_at_caret(self) -> bool {
        matches!(
            self,
            Self::Page { select: true, .. }
                | Self::Action(
                    Action::MoveBufferHome
                        | Action::MoveBufferEnd
                        | Action::SelectLeft
                        | Action::SelectRight
                        | Action::SelectUp
                        | Action::SelectDown
                        | Action::SelectHome
                        | Action::SelectEnd
                        | Action::SelectWordLeft
                        | Action::SelectWordRight
                        | Action::SelectVisualLineHome
                        | Action::SelectVisualLineEnd
                        | Action::SelectBufferHome
                        | Action::SelectBufferEnd
                        | Action::SelectAll
                )
        )
    }
}

/// Move the caret for `key`, or for the action of a chord that just completed.
///
/// Returns `false` when the caret cannot go any further, so the key passes on.
pub(crate) fn handle_view_caret_key(
    tree: &mut NodeTree,
    id: NodeId,
    key: KeyEvent,
    ctx: &mut KeyCtx<'_>,
) -> bool {
    let NodeKind::TextArea(ta) = &tree.node(id).kind else {
        return false;
    };
    if ta.disabled || !ta.is_view_only() {
        return false;
    }
    let action = ctx
        .chord_action
        .unwrap_or_else(|| ctx.keymap.resolve_action(key));
    let Some(step) = Step::resolve(key, action) else {
        return false;
    };
    let Some(lines) = ta.visual_cache.latest_lines().filter(|l| !l.is_empty()) else {
        return false;
    };
    let visible = visible_rows(tree, id);
    // Text that shows whole has no pages: the key is for whatever scrolls around it.
    if matches!(step, Step::Page { .. }) && lines.len() <= visible.len() {
        return false;
    }
    if ctx.chord_action.is_none() && handle_key_interceptor(ta.key_interceptor.as_ref(), key) {
        return true;
    }

    let sentinel = sentinel_info_for(
        ta.image_mode,
        ta.images.len(),
        &ta.image_placeholder,
        &ta.sentinels,
    );
    let rows = VisualRows {
        lines,
        sentinel: sentinel.as_ref(),
        tab_stop: ta.tab_display_width as usize,
        virtual_texts: &ta.virtual_texts,
    };
    let editor = ctx
        .textarea_history
        .entry(id)
        .or_insert_with(|| TextEditor::new(ta.value.as_ref()));
    let mut editor = editor.sync_for_widget(&ta.value, ta.cursor, ta.anchor, None, false);
    let before = (editor.cursor(), editor.anchor());

    let row = visual_line_for_cursor(lines, editor.cursor());
    if !step.starts_at_caret() && !visible.is_empty() && !visible.contains(&row) {
        let nearest = if row < visible.start {
            visible.start
        } else {
            visible.end - 1
        };
        let col = rows.goal_col(&editor);
        let byte = rows.byte_at(&ta.value, nearest, col);
        editor.set_cursor(byte);
        editor.set_visual_nav_col(Some(col));
    }

    let page = match step {
        Step::Page { down, .. } => {
            let page = visible.len().saturating_sub(1).max(1) as isize;
            if down { page } else { -page }
        }
        Step::Action(_) => 0,
    };
    match step {
        Step::Page { select, .. } => {
            perform_visual_row_nav(&mut editor, rows, page, select);
        }
        Step::Action(action) if step.is_vertical() => {
            perform_visual_vertical_nav(
                &mut editor,
                action,
                rows.lines,
                rows.sentinel,
                rows.tab_stop,
                rows.virtual_texts,
            );
        }
        Step::Action(action) if step.is_visual_line_edge() => {
            perform_visual_line_edge_nav(&mut editor, action, lines);
        }
        Step::Action(action) => {
            editor.handle_action(action);
        }
    }
    if !step.is_vertical() {
        editor.set_visual_nav_col(None);
    }
    if !step.is_visual_line_edge() {
        editor.visual_row_end = None;
    }
    let after = (editor.cursor(), editor.anchor());
    drop(editor);
    if after == before {
        return false;
    }

    let follow = if step == Step::Action(Action::SelectAll) {
        Follow::Stay
    } else {
        Follow::Caret { page }
    };
    place_view_caret(tree, id, after.0, after.1, follow);
    true
}

/// What the view does when the caret moves.
#[derive(Clone, Copy)]
pub(crate) enum Follow {
    /// Stay on the rows it shows. Selecting everything does not take the reader to the end.
    Stay,
    /// Turn `page` rows, then scroll until the caret shows.
    Caret { page: isize },
}

/// Put the caret of view-only text at `cursor`, report it, and bring it into view.
pub(crate) fn place_view_caret(
    tree: &mut NodeTree,
    id: NodeId,
    cursor: usize,
    anchor: Option<usize>,
    follow: Follow,
) {
    let NodeKind::TextArea(ta) = &mut tree.node_mut(id).kind else {
        return;
    };
    ta.set_view_caret(cursor, anchor);
    ta.view_caret.shown = true;
    ta.smooth_scroll.cancel_at(ta.scroll_offset);
    ta.cancelled_scroll_to_line = ta.scroll_to_line;
    ta.emit_view_caret();
    match follow {
        Follow::Stay => ta.hold_scroll(),
        Follow::Caret { page } => reveal_view_caret(tree, id, page),
    }
}

/// Scroll the text area, and every view around it, until its caret shows.
fn reveal_view_caret(tree: &mut NodeTree, id: NodeId, page: isize) {
    let node = tree.node_mut(id);
    let rect = node.rect;
    let NodeKind::TextArea(ta) = &mut node.kind else {
        return;
    };
    let Some(lines) = ta.visual_cache.latest_lines() else {
        return;
    };
    let total = lines.len();
    let row = visual_line_for_cursor(lines, ta.cursor);
    let visible = ta.geometry.viewport_height;
    if visible == 0 {
        return;
    }

    let max_offset = total.saturating_sub(visible as usize);
    let turned = ta.scroll_offset.saturating_add_signed(page).min(max_offset);
    let next = smart_list_offset(turned, row, total, visible);
    let scrolled = next != ta.scroll_offset;
    ta.scroll_offset = next;
    ta.scroll_override = None;
    ta.h_scroll_override = (!ta.wrap).then(|| ta.h_offset_for_caret());
    ta.h_scroll_offset = ta.h_scroll_override.unwrap_or(0);
    if scrolled {
        ta.smooth_scroll.cancel_at(next);
        emit_scroll(ta, scroll_metrics(total, visible as usize, next));
    }

    let Some(mut caret) = ta.metrics(rect).editor_cursor.map(|cursor| cursor.rect) else {
        return;
    };
    // The page turns in the nearest view that has one to turn.
    let mut page = if max_offset == 0 { page } else { 0 };
    let mut below = id;
    while let Some(parent) = tree.node(below).parent {
        match &tree.node(parent).kind {
            NodeKind::ScrollView(sv) => {
                let turns = sv.axis.vertical_enabled() && sv.max_offset > 0;
                let moved_up = scroll_view::reveal(tree, parent, caret, page);
                caret.y = caret.y.saturating_sub(moved_up as i16);
                if turns {
                    page = 0;
                }
            }
            NodeKind::PanView(_) => {
                let before = tree.node(id).rect;
                pan_view::reveal(tree, below, crate::Rect::default(), caret, None);
                let after = tree.node(id).rect;
                caret.x = caret.x.saturating_add(after.x.saturating_sub(before.x));
                caret.y = caret.y.saturating_add(after.y.saturating_sub(before.y));
            }
            _ => {}
        }
        below = parent;
    }
}

/// The rows of a text area that are on screen, inside every view that scrolls it.
fn visible_rows(tree: &NodeTree, id: NodeId) -> Range<usize> {
    let node = tree.node(id);
    let NodeKind::TextArea(ta) = &node.kind else {
        return 0..0;
    };
    // Rectangles are those of the last layout, before any scrolling this input already caused.
    let mut pending = 0;
    let mut ancestor = node.parent;
    while let Some(parent) = ancestor {
        let parent = tree.node(parent);
        if let NodeKind::ScrollView(sv) = &parent.kind {
            pending += scroll_view::rows_since_layout(sv);
        }
        ancestor = parent.parent;
    }
    let top = i32::from(ta.content_rect(node.rect).y) - pending;
    let bottom = top + i32::from(ta.geometry.viewport_height);
    let clip = crate::render::tree::scroll_view_clip_rect(
        tree,
        node.parent,
        crate::render::layout::Rect::new(0, 0, 0, 0),
    );
    let (first, last) = clip.map_or((top, bottom), |clip| {
        let clip_top = i32::from(clip.y);
        (top.max(clip_top), bottom.min(clip_top + i32::from(clip.h)))
    });
    let row = |y: i32| {
        ta.scroll_offset
            .saturating_add((y - top).max(0) as usize)
            .min(ta.visual_lines_count)
    };
    row(first)..row(last.max(first))
}
