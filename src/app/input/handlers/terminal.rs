//! Terminal keyboard and scroll-wheel handlers.

use std::sync::Arc;

use crate::clipboard::asking::Wanted;
use crate::clipboard::{ClipboardConfig, ClipboardPasteContent, ClipboardService};
use crate::core::event::{KeyCode, KeyEvent, KeyMods, MouseEvent};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::utils::hints::{HintKind, HintScan, HintSpan};
use crate::widgets::internal::{
    TerminalLinkHover, apply_scroll_action, terminal_mouse_content_rect, terminal_node_copy_text,
};
use crate::widgets::{ScrollEvent, ScrollMetrics, TerminalLinkEvent, TerminalLinkKind};
use crate::widgets::{TerminalInputKind, TerminalPasteShortcutBehavior, encode_paste};

/// A link activation resolved from one terminal cell.
pub(crate) struct TerminalLinkHit {
    pub node_id: NodeId,
    pub event: TerminalLinkEvent,
    pub callback: crate::callback::Callback<TerminalLinkEvent>,
}

/// A link hover resolved from one terminal cell.
struct TerminalLinkHoverHit {
    node_id: NodeId,
    event: TerminalLinkEvent,
    spans: Arc<[HintSpan]>,
    on_link_hover: Option<crate::callback::Callback<Option<TerminalLinkEvent>>>,
}

/// Resolve a link press, including modifier and ancestor-capture policy.
pub(crate) fn modified_link_hit(tree: &NodeTree, mouse: MouseEvent) -> Option<TerminalLinkHit> {
    let hit = tree.hit_test(mouse.x as i16, mouse.y as i16)?;
    let NodeKind::Terminal(term) = &tree.node(hit).kind else {
        return None;
    };
    term.on_link_activate.as_ref()?;
    if !mods_contain(term.link_activation_mods, mouse.mods)
        || crate::app::input::mouse::ancestor_mouse_region_captures_mods(tree, hit, mouse.mods)
    {
        return None;
    }
    link_hit_at_node(tree, hit, mouse)
}

/// Resolve a modifier-hovered link, including hover-only terminals.
fn modified_link_hover_hit(tree: &NodeTree, mouse: MouseEvent) -> Option<TerminalLinkHoverHit> {
    let hit = tree.hit_test(mouse.x as i16, mouse.y as i16)?;
    let NodeKind::Terminal(term) = &tree.node(hit).kind else {
        return None;
    };
    if term.on_link_activate.is_none() && term.on_link_hover.is_none() {
        return None;
    }
    if !mods_contain(term.link_activation_mods, mouse.mods)
        || crate::app::input::mouse::ancestor_mouse_region_captures_mods(tree, hit, mouse.mods)
    {
        return None;
    }
    let content = terminal_mouse_content_rect(tree, hit)?;
    if !content.contains(mouse.x as i16, mouse.y as i16) {
        return None;
    }
    let row = usize::from(mouse.y.saturating_sub(content.y.max(0) as u16));
    let col = usize::from(mouse.x.saturating_sub(content.x.max(0) as u16));
    let (uri, kind, spans) = terminal_link_at(term, row, col)?;
    Some(TerminalLinkHoverHit {
        node_id: hit,
        event: TerminalLinkEvent {
            uri,
            kind,
            row,
            col,
        },
        spans,
        on_link_hover: term.on_link_hover.clone(),
    })
}

/// Resolve a release against the same terminal that owned the press.
pub(crate) fn link_hit_at_node(
    tree: &NodeTree,
    node_id: NodeId,
    mouse: MouseEvent,
) -> Option<TerminalLinkHit> {
    if tree.hit_test(mouse.x as i16, mouse.y as i16)? != node_id {
        return None;
    }
    let NodeKind::Terminal(term) = &tree.node(node_id).kind else {
        return None;
    };
    let callback = term.on_link_activate.clone()?;
    let content = terminal_mouse_content_rect(tree, node_id)?;
    if !content.contains(mouse.x as i16, mouse.y as i16) {
        return None;
    }
    let row = usize::from(mouse.y.saturating_sub(content.y.max(0) as u16));
    let col = usize::from(mouse.x.saturating_sub(content.x.max(0) as u16));
    let (uri, kind, _spans) = terminal_link_at(term, row, col)?;
    Some(TerminalLinkHit {
        node_id,
        event: TerminalLinkEvent {
            uri: uri.clone(),
            kind,
            row,
            col,
        },
        callback,
    })
}

fn terminal_link_at(
    term: &crate::widgets::internal::TerminalNode,
    row: usize,
    col: usize,
) -> Option<(Arc<str>, TerminalLinkKind, Arc<[HintSpan]>)> {
    if let Some(clicked) = term.hyperlinks.iter().find(|link| link.contains(row, col)) {
        let mut related = term
            .hyperlinks
            .iter()
            .filter(|link| link.uri == clicked.uri)
            .collect::<Vec<_>>();
        related.sort_by_key(|link| (link.row, link.start_col));
        let clicked_index = related
            .iter()
            .position(|link| std::ptr::eq(*link, clicked))?;
        let mut first = clicked_index;
        while first > 0
            && hyperlink_spans_connect(
                term.viewport_cols,
                &term.wrapped_rows,
                related[first - 1],
                related[first],
            )
        {
            first -= 1;
        }
        let mut last = clicked_index + 1;
        while last < related.len()
            && hyperlink_spans_connect(
                term.viewport_cols,
                &term.wrapped_rows,
                related[last - 1],
                related[last],
            )
        {
            last += 1;
        }
        let spans = related[first..last]
            .iter()
            .map(|link| HintSpan {
                row: link.row,
                start_col: link.start_col,
                end_col: link.end_col,
            })
            .collect::<Vec<_>>();
        return Some((
            clicked.uri.clone(),
            TerminalLinkKind::Hyperlink,
            spans.into(),
        ));
    }

    let mut scan = HintScan::new()
        .paths(term.link_paths.is_some())
        .file_names(term.link_paths.is_some())
        .git_shas(false);
    for pattern in &term.link_patterns {
        scan = scan.custom(pattern.tag(), pattern.clone());
    }
    let matched = scan
        .scan_wrapped_row(&term.text, &term.wrapped_rows, row)
        .into_iter()
        .find(|matched| {
            matched
                .spans
                .iter()
                .any(|span| span.row == row && (span.start_col..span.end_col).contains(&col))
        })?;
    let kind = match matched.kind {
        HintKind::Url => TerminalLinkKind::Url,
        HintKind::Path
            if term
                .link_paths
                .as_ref()
                .is_some_and(|filter| filter.accepts(&matched.text)) =>
        {
            TerminalLinkKind::Path
        }
        HintKind::Custom(tag) => TerminalLinkKind::Custom(tag),
        _ => return None,
    };
    Some((matched.text.into(), kind, matched.spans.into()))
}

fn hyperlink_spans_connect(
    viewport_cols: usize,
    wrapped_rows: &[bool],
    left: &crate::widgets::TerminalHyperlink,
    right: &crate::widgets::TerminalHyperlink,
) -> bool {
    if left.row == right.row {
        return left.end_col == right.start_col;
    }
    right.row == left.row + 1
        && left.end_col == viewport_cols
        && right.start_col == 0
        && wrapped_rows.get(left.row).copied().unwrap_or(false)
}

fn mods_contain(required: KeyMods, actual: KeyMods) -> bool {
    (!required.ctrl || actual.ctrl)
        && (!required.alt || actual.alt)
        && (!required.shift || actual.shift)
        && (!required.super_key || actual.super_key)
}

/// Update the one terminal link painted as modifier-hovered and notify `on_link_hover` on change.
fn update_link_hover(
    tree: &mut NodeTree,
    previous: Option<crate::app::interaction_state::TerminalLinkHoverState>,
    mouse: MouseEvent,
) -> (
    Option<crate::app::interaction_state::TerminalLinkHoverState>,
    bool,
) {
    let next = modified_link_hover_hit(tree, mouse).map(|hit| {
        let hover = TerminalLinkHover {
            uri: hit.event.uri.clone(),
            kind: hit.event.kind,
            spans: hit.spans,
        };
        (
            crate::app::interaction_state::TerminalLinkHoverState {
                node_id: hit.node_id,
                hover,
                on_link_hover: hit.on_link_hover,
            },
            hit.event,
        )
    });
    let next_id = next.as_ref().map(|(state, _)| state.node_id);
    let mut dirty = false;

    if let Some(previous) = previous
        .as_ref()
        .filter(|previous| Some(previous.node_id) != next_id)
        && tree.is_valid(previous.node_id)
        && let NodeKind::Terminal(term) = &mut tree.node_mut(previous.node_id).kind
    {
        dirty |= term.link_hover.take().is_some();
    }

    if let Some((next_state, _)) = next.as_ref()
        && let NodeKind::Terminal(term) = &mut tree.node_mut(next_state.node_id).kind
        && term.link_hover.as_ref() != Some(&next_state.hover)
    {
        term.link_hover = Some(next_state.hover.clone());
        dirty = true;
    }

    match (&previous, &next) {
        (Some(prev), Some((next_state, next_event))) if prev.node_id == next_state.node_id => {
            if prev.hover != next_state.hover {
                if let Some(cb) = &next_state.on_link_hover {
                    cb.emit(Some(next_event.clone()));
                } else if let Some(cb) = &prev.on_link_hover {
                    cb.emit(None);
                }
            }
        }
        _ => {
            if let Some(prev) = &previous
                && let Some(cb) = &prev.on_link_hover
            {
                cb.emit(None);
            }
            if let Some((next_state, next_event)) = &next
                && let Some(cb) = &next_state.on_link_hover
            {
                cb.emit(Some(next_event.clone()));
            }
        }
    }

    (next.map(|(state, _)| state), dirty)
}

/// Drop any active terminal link hover and notify its callback.
pub(crate) fn clear_link_hover(
    tree: &mut NodeTree,
    state: &mut crate::app::interaction_state::MouseTrackingState,
) -> bool {
    let Some(previous) = state.terminal_link_hover.take() else {
        return false;
    };
    let dirty = if tree.is_valid(previous.node_id)
        && let NodeKind::Terminal(term) = &mut tree.node_mut(previous.node_id).kind
    {
        term.link_hover.take().is_some()
    } else {
        false
    };
    if let Some(cb) = &previous.on_link_hover {
        cb.emit(None);
    }
    dirty
}

/// Re-evaluate terminal link hover under the stationary pointer after layout or content changes.
///
/// Reuses `update_link_hover` so hit testing (including overlays), content geometry, filters,
/// custom patterns, and modifier policy all stay on one path. Emits `on_link_hover` only when the
/// resolved link actually changes, and returns any node ids whose painted `link_hover` changed.
pub(crate) fn revalidate_link_hover(
    tree: &mut NodeTree,
    state: &mut crate::app::interaction_state::MouseTrackingState,
) -> [Option<NodeId>; 2] {
    let has_active = state.terminal_link_hover.is_some();
    let pointer = state.last_mouse.get();
    let mods = state.last_pointer_mods;
    if !has_active && (!tree.has_terminal_link_hover() || pointer.is_none()) {
        return [None, None];
    }
    let Some((x, y)) = pointer else {
        let prev_id = state.terminal_link_hover.as_ref().map(|h| h.node_id);
        return if clear_link_hover(tree, state) {
            [prev_id, None]
        } else {
            [None, None]
        };
    };
    let prev_id = state.terminal_link_hover.as_ref().map(|h| h.node_id);
    let previous = state.terminal_link_hover.take();
    let (next, dirty) = update_link_hover(
        tree,
        previous,
        MouseEvent {
            x,
            y,
            kind: crate::core::event::MouseKind::Moved,
            mods,
        },
    );
    let next_id = next.as_ref().map(|h| h.node_id);
    state.terminal_link_hover = next;
    if !dirty {
        return [None, None];
    }
    if prev_id == next_id {
        [next_id, None]
    } else {
        [prev_id, next_id]
    }
}

/// Handle keyboard input for a focused Terminal node.
pub(crate) fn handle_key(
    tree: &mut NodeTree,
    id: NodeId,
    key: KeyEvent,
    ctx: &mut super::KeyCtx<'_>,
) -> bool {
    if preflight_key(tree, id, key, ctx.clipboard, ctx.clipboard_config).is_consumed() {
        return true;
    }
    let forward = forward_key(tree, id, key);
    if let Some(level) = forward.dirty_override() {
        ctx.dirty_override = Some(level);
    }
    forward.handled
}

/// Paste with a key that waited for the clipboard, or pass it on when that has nothing for it.
pub(crate) fn handle_late_key(
    tree: &mut NodeTree,
    id: NodeId,
    key: KeyEvent,
    ctx: &super::KeyCtx<'_>,
) {
    if preflight_key(tree, id, key, ctx.clipboard, ctx.clipboard_config)
        == TerminalPreflightResult::Forward
    {
        forward_key(tree, id, key);
    }
}

/// Performable terminal-local clipboard/paste handling before app commands.
pub(crate) fn preflight_key(
    tree: &mut NodeTree,
    id: NodeId,
    key: KeyEvent,
    clipboard: &ClipboardService,
    clipboard_config: &ClipboardConfig,
) -> TerminalPreflightResult {
    let node = tree.node(id);
    let NodeKind::Terminal(node) = &node.kind else {
        return TerminalPreflightResult::NotApplicable;
    };

    let is_ctrl_c = key.mods.ctrl && matches!(key.code, KeyCode::Char('C') | KeyCode::Char('c'));
    let is_plain_ctrl_v = key.mods.ctrl
        && !key.mods.shift
        && !key.mods.alt
        && !key.mods.super_key
        && matches!(key.code, KeyCode::Char('V') | KeyCode::Char('v'));
    let has_selection = node.selection.as_ref().is_some_and(|sel| !sel.is_empty());

    let is_clipboard_paste = is_plain_ctrl_v
        && node.paste_shortcut_behavior == TerminalPasteShortcutBehavior::Performable
        || key.mods.ctrl
            && key.mods.shift
            && !key.mods.alt
            && !key.mods.super_key
            && matches!(key.code, KeyCode::Char('V') | KeyCode::Char('v'));
    if is_clipboard_paste && let Some(callback) = node.on_paste.as_ref() {
        let result = paste_clipboard_content(
            callback,
            clipboard,
            clipboard_config,
            crate::PasteOrigin::Clipboard,
        );
        if clipboard.paste_later(Wanted::Pane(key)) {
            return TerminalPreflightResult::Consumed;
        }
        return result;
    }

    if is_plain_ctrl_v && node.paste_shortcut_behavior == TerminalPasteShortcutBehavior::Performable
    {
        let Some(on_input) = node.on_input.as_ref() else {
            return TerminalPreflightResult::Forward;
        };
        let read = clipboard.paste(|clipboard| clipboard.read_terminal_paste());
        if clipboard.paste_later(Wanted::Pane(key)) {
            return TerminalPreflightResult::Consumed;
        }
        match read {
            Ok(ClipboardPasteContent::Text(text)) => {
                let text = truncate_paste(&text, clipboard_config.paste_max_bytes);
                let bytes = encode_paste(&text, node.input_key_modes());
                on_input.emit(crate::widgets::TerminalInputEvent {
                    kind: TerminalInputKind::Paste,
                    key: Some(key),
                    bytes: bytes.into(),
                });
                return TerminalPreflightResult::Consumed;
            }
            Ok(ClipboardPasteContent::Rich | ClipboardPasteContent::Unavailable) => {
                return TerminalPreflightResult::Forward;
            }
            Err(err) => {
                clipboard.report_error(err);
                return TerminalPreflightResult::Consumed;
            }
        }
    }

    if is_ctrl_c && (has_selection || key.mods.shift) {
        if let Some(sel) = node.selection.as_ref()
            && !sel.is_empty()
        {
            let text = terminal_node_copy_text(node, sel);
            if !text.is_empty() {
                if let Err(err) = clipboard.write_clipboard_text(&text) {
                    clipboard.report_error(err);
                }
                if clipboard_config.enable_osc52 {
                    clipboard.relay_osc52(&text);
                }
                if clipboard_config.enable_primary_selection
                    && clipboard.supports_primary_selection()
                    && let Err(err) = clipboard.write_primary_selection_text(&text)
                    && !matches!(err, crate::clipboard::ClipboardError::Unsupported { .. })
                {
                    clipboard.report_error(err);
                }
            }
        }
        return TerminalPreflightResult::Consumed;
    }

    if key.mods.ctrl
        && key.mods.shift
        && matches!(key.code, KeyCode::Char('V') | KeyCode::Char('v'))
    {
        let NodeKind::Terminal(node) = &tree.node(id).kind else {
            return TerminalPreflightResult::NotApplicable;
        };
        if let Some(on_input) = node.on_input.as_ref() {
            let read = clipboard.paste(|clipboard| clipboard.read_clipboard_text());
            if clipboard.paste_later(Wanted::Pane(key)) {
                return TerminalPreflightResult::Consumed;
            }
            match read {
                Ok(text) => {
                    let text = truncate_paste(&text, clipboard_config.paste_max_bytes);
                    let bytes = encode_paste(&text, node.input_key_modes());
                    on_input.emit(crate::widgets::TerminalInputEvent {
                        kind: TerminalInputKind::Paste,
                        key: Some(key),
                        bytes: bytes.into(),
                    });
                }
                Err(err) => clipboard.report_error(err),
            }
            return TerminalPreflightResult::Consumed;
        }
        return TerminalPreflightResult::NotConsumed;
    }

    if is_ctrl_c || (key.mods.ctrl && key.mods.shift) {
        return TerminalPreflightResult::NotConsumed;
    }

    TerminalPreflightResult::NotApplicable
}

fn paste_clipboard_content(
    callback: &crate::Callback<crate::widgets::TerminalPasteEvent>,
    clipboard: &ClipboardService,
    config: &ClipboardConfig,
    origin: crate::PasteOrigin,
) -> TerminalPreflightResult {
    let read = clipboard.paste(|clipboard| clipboard.read_content(config));
    let content = match read {
        Ok(Some(crate::ClipboardContent::Text(text))) => {
            crate::ClipboardContent::Text(truncate_paste(&text, config.paste_max_bytes))
        }
        Ok(Some(content)) => content,
        Ok(None) => return TerminalPreflightResult::Forward,
        Err(err) => {
            clipboard.report_error(err);
            return TerminalPreflightResult::Consumed;
        }
    };
    callback.emit(crate::widgets::TerminalPasteEvent { content, origin });
    TerminalPreflightResult::Consumed
}

/// What forwarding a key to a terminal did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TerminalKeyForward {
    /// The terminal had an `on_key` handler and it claimed the key.
    pub handled: bool,
    /// Node state the renderer reads changed here — only a live selection being dropped.
    ///
    /// The key itself changes nothing on screen: it becomes bytes for the child program, and
    /// whatever the child draws in response arrives later as output. So a forwarded key must not
    /// claim a frame on its own; the snapshot the output produces is what asks for one.
    pub mutated: bool,
}

impl TerminalKeyForward {
    /// The dirty level a forwarded key deserves, or [`None`] to leave the generic handled-key
    /// level in place. Mirrors [`crate::app::copy_feedback`]: handled without mutating means
    /// handled without repainting.
    pub(crate) fn dirty_override(self) -> Option<crate::app::runner::DirtyLevel> {
        (self.handled && !self.mutated).then_some(crate::app::runner::DirtyLevel::None)
    }
}

/// Forward unmatched keys to terminal callbacks.
pub(crate) fn forward_key(tree: &mut NodeTree, id: NodeId, key: KeyEvent) -> TerminalKeyForward {
    let node = tree.node(id);
    let NodeKind::Terminal(node) = &node.kind else {
        return TerminalKeyForward::default();
    };

    let on_key_cb = node.on_key.clone();
    let mutated = on_key_cb.is_some() && drop_selection(tree, id);

    TerminalKeyForward {
        handled: on_key_cb.is_some_and(|handler| handler.handle(key)),
        mutated,
    }
}

/// Give a key focus and shortcuts do not see, such as a release or a modifier on its own, to a
/// terminal whose key handler asked for every key event. Returns whether it took the key. A
/// selection stays: the key types nothing.
pub(crate) fn forward_every_key_event(tree: &NodeTree, id: NodeId, key: KeyEvent) -> bool {
    let NodeKind::Terminal(node) = &tree.node(id).kind else {
        return false;
    };
    node.on_key
        .as_ref()
        .filter(|handler| handler.wants_every_key_event())
        .is_some_and(|handler| handler.handle(key))
}

/// Drop the selection, as input does. Returns whether there was one.
fn drop_selection(tree: &mut NodeTree, id: NodeId) -> bool {
    let NodeKind::Terminal(node) = &mut tree.node_mut(id).kind else {
        return false;
    };
    if node.selection.as_ref().is_none_or(|sel| sel.is_empty()) {
        return false;
    }
    node.selection = None;
    if let Some(cb) = node.on_selection.clone() {
        cb.emit(crate::widgets::TerminalSelectionEvent {
            selection: None,
            text: None,
            pointer: None,
            host_focus: None,
        });
    }
    true
}

/// Pass text on to the program as it is. Returns whether that dropped a selection.
pub(crate) fn handle_text(tree: &mut NodeTree, id: NodeId, text: &str) -> bool {
    let NodeKind::Terminal(node) = &tree.node(id).kind else {
        return false;
    };
    #[cfg(feature = "native-pane")]
    if let Some(route) = &node.pane_frame
        && route.send(crate::host::HostEvent::Text(text.to_owned()))
    {
        return false;
    }
    let Some(on_input) = node.on_input.clone() else {
        return false;
    };
    let dropped = drop_selection(tree, id);
    on_input.emit(crate::widgets::TerminalInputEvent {
        kind: TerminalInputKind::Text,
        key: None,
        bytes: text.as_bytes().into(),
    });
    dropped
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalPreflightResult {
    Consumed,
    Forward,
    NotApplicable,
    NotConsumed,
}

impl TerminalPreflightResult {
    pub(crate) fn is_consumed(self) -> bool {
        matches!(self, Self::Consumed)
    }
}

pub(crate) fn handle_paste(
    tree: &mut NodeTree,
    id: NodeId,
    text: &str,
    origin: crate::PasteOrigin,
    ctx: &super::KeyCtx<'_>,
) -> bool {
    let node = tree.node(id);
    let NodeKind::Terminal(node) = &node.kind else {
        return false;
    };

    if let Some(callback) = node.on_paste.as_ref() {
        // Some host terminals signal an image paste with an empty bracketed paste.
        if text.is_empty() && origin == crate::PasteOrigin::Terminal {
            paste_clipboard_content(callback, ctx.clipboard, ctx.clipboard_config, origin);
            ctx.clipboard.paste_later(Wanted::Content(origin));
            return true;
        }
        callback.emit(crate::widgets::TerminalPasteEvent {
            content: crate::ClipboardContent::Text(text.to_owned()),
            origin,
        });
        return true;
    }
    let Some(on_input) = node.on_input.as_ref() else {
        return false;
    };

    let bytes = encode_paste(text, node.input_key_modes());
    on_input.emit(crate::widgets::TerminalInputEvent {
        kind: TerminalInputKind::Paste,
        key: None,
        bytes: bytes.into(),
    });
    true
}

/// Whether `handle_scroll` would consume `action` for this Terminal node.
pub(crate) fn can_scroll(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> bool {
    let NodeKind::Terminal(term) = &tree.node(id).kind else {
        return false;
    };
    terminal_scroll_target(term, action).is_some()
}

/// Handle scroll-wheel events for a Terminal node.
pub(crate) fn handle_scroll(
    tree: &mut NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> bool {
    let NodeKind::Terminal(term) = &mut tree.node_mut(id).kind else {
        return false;
    };

    let Some((next_scrollback, metrics)) = terminal_scroll_target(term, action) else {
        return false;
    };

    term.scrollback_offset = next_scrollback;
    term.scroll_override = Some(next_scrollback);
    if let Some(cb) = term.on_scroll_to.as_ref() {
        cb.emit(next_scrollback);
    } else if let Some(cb) = term.on_scroll.as_ref() {
        cb.emit(ScrollEvent {
            offset: next_scrollback,
            metrics,
            source_line: None,
        });
    }
    true
}

pub(crate) fn terminal_scroll_target(
    term: &crate::widgets::internal::TerminalNode,
    action: crate::widgets::internal::ScrollAction,
) -> Option<(usize, ScrollMetrics)> {
    let total = term.viewport_rows + term.total_scrollback_rows;
    let visible = term.viewport_rows;
    if !term.scroll_wheel || term.total_scrollback_rows == 0 || visible == 0 || total <= visible {
        return None;
    }
    let metrics = ScrollMetrics {
        len: total,
        visible,
        max_offset: term.total_scrollback_rows,
    };
    let std_offset = term
        .total_scrollback_rows
        .saturating_sub(term.scrollback_offset);
    let next_std = apply_scroll_action(std_offset, metrics, action).min(metrics.max_offset);
    let next_scrollback = term.total_scrollback_rows.saturating_sub(next_std);
    (next_scrollback != term.scrollback_offset).then_some((next_scrollback, metrics))
}

/// Truncate a paste string to at most `max_bytes`, ensuring we don't split a
/// multi-byte UTF-8 character.
fn truncate_paste(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || text.len() <= max_bytes {
        return text.to_string();
    }

    text[..text.floor_char_boundary(max_bytes)].to_string()
}
