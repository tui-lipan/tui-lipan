//! Focus group traversal, entry resolution, memory, ScrollView reveal, and type-to-search.

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::app::focus_service;
use crate::app::input::handlers::KeyCtx;
use crate::app::input::keyboard;
use crate::app::input::keymap::Action;
use crate::core::element::Key;
use crate::core::event::{KeyCode, KeyEvent};
use crate::core::focus_group::FocusGroupAxis;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::widgets::{
    FocusScope, ScrollEvent, ScrollMetrics, calc_scroll_view_window, normalize_input_offset,
};

#[derive(Clone, Debug)]
struct RememberedItem {
    item_key: Option<Key>,
    item_id: NodeId,
    leaf_key: Option<Key>,
}

/// Remembers the last focused item of each [`FocusGroup`](crate::FocusGroup).
#[derive(Clone, Default)]
pub(crate) struct FocusGroupMemory {
    by_node: FxHashMap<NodeId, RememberedItem>,
    by_key: FxHashMap<Key, RememberedItem>,
}

impl FocusGroupMemory {
    pub(crate) fn is_empty(&self) -> bool {
        self.by_node.is_empty() && self.by_key.is_empty()
    }

    pub(crate) fn prune(&mut self, tree: &NodeTree) {
        if self.by_node.is_empty() {
            return;
        }
        self.by_node
            .retain(|id, _| tree.is_valid(*id) && tree.node(*id).has_focus_group);
    }

    fn get(&self, tree: &NodeTree, group_id: NodeId) -> Option<&RememberedItem> {
        if let Some(key) = tree.node(group_id).key.as_ref()
            && let Some(item) = self.by_key.get(key)
        {
            return Some(item);
        }
        self.by_node.get(&group_id)
    }
}

/// Record `focused` in every ancestor focus group's memory.
pub(crate) fn record_focus_memory(tree: &mut NodeTree, focused: Option<NodeId>) {
    if !tree.has_focus_groups() {
        return;
    }
    let Some(focused_id) = focused.filter(|&id| tree.is_valid(id) && !tree.node(id).inert) else {
        return;
    };

    let leaf_key = tree.node(focused_id).key.clone();
    let mut direct_item = focused_id;
    let mut cur = tree.node(focused_id).parent;
    let mut records: SmallVec<[(NodeId, Option<Key>, RememberedItem); 4]> = SmallVec::new();

    while let Some(nid) = cur {
        if !tree.is_valid(nid) {
            break;
        }
        let node = tree.node(nid);
        if node.inert || node.portal_suppressed || node.focus_scope() == FocusScope::Exclude {
            break;
        }
        if node.has_focus_group {
            let item_key = tree.node(direct_item).key.clone();
            let remembered = RememberedItem {
                item_key,
                item_id: direct_item,
                leaf_key: leaf_key.clone(),
            };
            records.push((nid, node.key.clone(), remembered));
            direct_item = nid;
        }
        if node.focus_scope() == FocusScope::Contain {
            break;
        }
        cur = node.parent;
    }

    for (group_id, group_key, remembered) in records {
        if let Some(key) = group_key {
            tree.focus_group_memory
                .by_key
                .insert(key, remembered.clone());
        }
        tree.focus_group_memory.by_node.insert(group_id, remembered);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupItem {
    Widget(NodeId),
    Group(NodeId),
}

impl GroupItem {
    fn node_id(self) -> NodeId {
        match self {
            Self::Widget(id) | Self::Group(id) => id,
        }
    }
}

/// Collect the direct items of `group_id` in tree order.
///
/// Items are focusable, enabled, visible descendants. `tab_stop(false)` members count.
/// Nested groups with at least one enabled item count as a single [`GroupItem::Group`].
/// `FocusScope::Exclude` subtrees are skipped and `FocusScope::Contain` subtrees are opaque.
pub(crate) fn collect_group_items(
    tree: &NodeTree,
    group_id: NodeId,
    focused: Option<NodeId>,
) -> Vec<GroupItem> {
    let mut out = Vec::new();
    if !tree.is_valid(group_id) {
        return out;
    }
    collect_children(tree, group_id, focused, &mut out);
    out
}

fn collect_children(
    tree: &NodeTree,
    parent_id: NodeId,
    focused: Option<NodeId>,
    out: &mut Vec<GroupItem>,
) {
    let node = tree.node(parent_id);
    let skip_hidden_local = tree.hidden_local_popover_content(parent_id, focused);
    for &cid in &node.children {
        if Some(cid) == skip_hidden_local || !tree.is_valid(cid) {
            continue;
        }
        let child = tree.node(cid);
        if child.inert || child.portal_suppressed || child.focus_scope() == FocusScope::Exclude {
            continue;
        }
        if child.focus_scope() == FocusScope::Contain {
            if child.is_focusable() {
                out.push(GroupItem::Widget(cid));
            }
            continue;
        }
        if child.has_focus_group {
            if group_has_any_item(tree, cid, focused) {
                out.push(GroupItem::Group(cid));
            }
            continue;
        }
        if child.is_focusable() {
            out.push(GroupItem::Widget(cid));
        }
        collect_children(tree, cid, focused, out);
    }
}

fn group_has_any_item(tree: &NodeTree, group_id: NodeId, focused: Option<NodeId>) -> bool {
    let node = tree.node(group_id);
    let skip_hidden_local = tree.hidden_local_popover_content(group_id, focused);
    for &cid in &node.children {
        if Some(cid) == skip_hidden_local || !tree.is_valid(cid) {
            continue;
        }
        let child = tree.node(cid);
        if child.inert || child.portal_suppressed || child.focus_scope() == FocusScope::Exclude {
            continue;
        }
        if child.focus_scope() == FocusScope::Contain {
            if child.is_focusable() {
                return true;
            }
            continue;
        }
        if child.has_focus_group {
            if group_has_any_item(tree, cid, focused) {
                return true;
            }
            continue;
        }
        if child.is_focusable() || group_has_any_item(tree, cid, focused) {
            return true;
        }
    }
    false
}

/// Whether `node_id` is a reachable focusable member of `group_id` (not separated by
/// `Exclude`, `Contain`, `inert`, or `portal_suppressed`).
pub(crate) fn is_member_of_group(tree: &NodeTree, group_id: NodeId, node_id: NodeId) -> bool {
    if !tree.is_valid(group_id) || !tree.is_valid(node_id) || group_id == node_id {
        return false;
    }
    if !tree.node(node_id).is_focusable() {
        return false;
    }
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            return false;
        }
        if id == group_id {
            return true;
        }
        let node = tree.node(id);
        if node.inert || node.portal_suppressed || node.focus_scope() == FocusScope::Exclude {
            return false;
        }
        if id != node_id && node.focus_scope() == FocusScope::Contain {
            return false;
        }
        cur = node.parent;
    }
    false
}

/// Whether `node_id` has any ancestor with a [`FocusGroup`](crate::FocusGroup).
pub(crate) fn has_ancestor_group(tree: &NodeTree, node_id: NodeId) -> bool {
    if !tree.has_focus_groups() || !tree.is_valid(node_id) {
        return false;
    }
    let mut cur = tree.node(node_id).parent;
    while let Some(pid) = cur {
        if !tree.is_valid(pid) {
            break;
        }
        let node = tree.node(pid);
        if node.inert || node.portal_suppressed || node.focus_scope() == FocusScope::Exclude {
            break;
        }
        if node.has_focus_group {
            return true;
        }
        if node.focus_scope() == FocusScope::Contain {
            break;
        }
        cur = node.parent;
    }
    false
}

/// Whether an ancestor [`FocusGroup`](crate::FocusGroup) of `focused_id` should see `key`
/// before ancestor `ScrollView`/`PanView` bubbling can consume it.
pub(crate) fn ancestor_group_claims_key_over_scroll_view(
    tree: &NodeTree,
    focused_id: NodeId,
    key: KeyEvent,
) -> bool {
    if !tree.has_focus_groups() || !tree.is_valid(focused_id) {
        return false;
    }
    let is_h_arrow = key.mods.is_empty() && matches!(key.code, KeyCode::Left | KeyCode::Right);
    let is_v_arrow = key.mods.is_empty() && matches!(key.code, KeyCode::Up | KeyCode::Down);
    let is_home_end = key.mods.is_empty() && matches!(key.code, KeyCode::Home | KeyCode::End);
    let is_printable = extract_printable_key_text(key).is_some();

    if !is_h_arrow && !is_v_arrow && !is_home_end && !is_printable {
        return false;
    }

    let mut cur = tree.node(focused_id).parent;
    while let Some(pid) = cur {
        if !tree.is_valid(pid) {
            break;
        }
        let node = tree.node(pid);
        if node.inert || node.portal_suppressed || node.focus_scope() == FocusScope::Exclude {
            break;
        }
        if let Some(group) = tree.focus_group(pid) {
            if is_home_end {
                return true;
            }
            if is_h_arrow && group.axis == FocusGroupAxis::Horizontal {
                return true;
            }
            if is_v_arrow && group.axis == FocusGroupAxis::Vertical {
                return true;
            }
            if is_printable && group.search_key.is_some() {
                return true;
            }
        }
        if node.focus_scope() == FocusScope::Contain {
            break;
        }
        cur = node.parent;
    }
    false
}

/// Resolve which focusable leaf to land on when entering `group_id`.
///
/// Precedence:
/// 1. `current_key` item (if set and enabled/visible),
/// 2. last focused item (by key when keyed, if `remember`),
/// 3. first enabled item.
///
/// Nested groups resolve recursively.
pub(crate) fn resolve_group_entry(
    tree: &NodeTree,
    group_id: NodeId,
    focused: Option<NodeId>,
) -> Option<NodeId> {
    let items = collect_group_items(tree, group_id, focused);
    if items.is_empty() {
        return None;
    }
    let group = tree.focus_group(group_id)?;

    // 1. current_key
    if let Some(ref current_key) = group.current_key
        && let Some(target) = resolve_key_in_items(tree, group_id, &items, current_key, focused)
    {
        return Some(target);
    }

    // 2. remember
    if group.remember
        && let Some(rem) = tree.focus_group_memory.get(tree, group_id)
    {
        if let Some(ref item_key) = rem.item_key {
            for &item in &items {
                if tree.node(item.node_id()).key.as_ref() == Some(item_key) {
                    return resolve_item(tree, item, focused);
                }
            }
        } else {
            for &item in &items {
                if item.node_id() == rem.item_id {
                    return resolve_item(tree, item, focused);
                }
            }
            if let Some(ref leaf_key) = rem.leaf_key {
                for &item in &items {
                    if let GroupItem::Group(gid) = item
                        && find_key_descendant_in_group(tree, gid, leaf_key, focused).is_some()
                    {
                        return resolve_group_entry(tree, gid, focused);
                    }
                }
            }
        }
    }

    // 3. first enabled item
    resolve_item(tree, items[0], focused)
}

fn resolve_item(tree: &NodeTree, item: GroupItem, focused: Option<NodeId>) -> Option<NodeId> {
    match item {
        GroupItem::Widget(wid) => Some(wid),
        GroupItem::Group(gid) => resolve_group_entry(tree, gid, focused),
    }
}

fn resolve_key_in_items(
    tree: &NodeTree,
    group_id: NodeId,
    items: &[GroupItem],
    target_key: &Key,
    focused: Option<NodeId>,
) -> Option<NodeId> {
    for &item in items {
        if node_matches_key_below(tree, group_id, item.node_id(), target_key) {
            return resolve_item(tree, item, focused);
        }
    }
    for &item in items {
        if let GroupItem::Group(gid) = item
            && let Some(found) = find_key_descendant_in_group(tree, gid, target_key, focused)
        {
            return Some(found);
        }
    }
    None
}

fn node_matches_key_below(
    tree: &NodeTree,
    ancestor_id: NodeId,
    node_id: NodeId,
    key: &Key,
) -> bool {
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        if id == ancestor_id || !tree.is_valid(id) {
            break;
        }
        let node = tree.node(id);
        if node.key.as_ref() == Some(key) {
            return true;
        }
        cur = node.parent;
    }
    false
}

fn find_key_descendant_in_group(
    tree: &NodeTree,
    group_id: NodeId,
    target_key: &Key,
    focused: Option<NodeId>,
) -> Option<NodeId> {
    let items = collect_group_items(tree, group_id, focused);
    resolve_key_in_items(tree, group_id, &items, target_key, focused)
}

fn find_focused_item_index(
    tree: &NodeTree,
    items: &[GroupItem],
    focused_id: NodeId,
) -> Option<usize> {
    items.iter().position(|&item| match item {
        GroupItem::Widget(wid) => wid == focused_id,
        GroupItem::Group(gid) => is_member_of_group(tree, gid, focused_id),
    })
}

/// Whether `focused_id` is a text editor (`Input` or `TextArea`, including `SearchPalette`'s
/// search input) and, if so, whether its live text is currently empty.
fn focused_text_editor_empty(tree: &NodeTree, focused_id: NodeId) -> Option<bool> {
    match &tree.node(focused_id).kind {
        NodeKind::Input(input) => {
            let text = input
                .uncontrolled
                .last_reported
                .as_ref()
                .map_or(input.value.as_ref(), |r| r.value.as_ref());
            Some(text.is_empty())
        }
        NodeKind::TextArea(ta) => {
            let text = ta
                .uncontrolled
                .last_reported
                .as_ref()
                .map_or(ta.value.as_ref(), |r| r.value.as_ref());
            Some(text.is_empty())
        }
        _ => None,
    }
}

/// Printable text carried by a `KeyEvent` (unmodified or Shift-only, non-control).
pub(crate) fn extract_printable_key_text(key: KeyEvent) -> Option<SmallVec<[u8; 8]>> {
    let mods = key.mods;
    if mods.ctrl || mods.alt || mods.super_key || mods.hyper || mods.meta {
        return None;
    }
    if let KeyCode::Char(c) = key.code {
        if c.is_control() {
            return None;
        }
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        return Some(SmallVec::from_slice(s.as_bytes()));
    }
    None
}

/// Outcome of offering a key to a single [`FocusGroup`](crate::FocusGroup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupKeyOutcome {
    Declined,
    Moved { target: NodeId, scrolled: bool },
    ForwardedSearch { target: NodeId },
}

/// Offer `key` to `group_id` while `focused_id` holds focus.
pub(crate) fn handle_group_key(
    tree: &mut NodeTree,
    group_id: NodeId,
    focused_id: NodeId,
    key: KeyEvent,
    key_ctx: &mut KeyCtx<'_>,
    seen_home_end_group: &mut bool,
    seen_search_group: &mut bool,
) -> GroupKeyOutcome {
    let Some(group) = tree.focus_group(group_id).cloned() else {
        return GroupKeyOutcome::Declined;
    };

    // 1. Navigation keys (unmodified arrows along axis, Home, End)
    if key.mods.is_empty() {
        let editor_empty = focused_text_editor_empty(tree, focused_id);

        if matches!(key.code, KeyCode::Home | KeyCode::End) {
            if *seen_home_end_group {
                return GroupKeyOutcome::Declined;
            }
            *seen_home_end_group = true;
            if editor_empty.is_some() {
                return GroupKeyOutcome::Declined;
            }
            let items = collect_group_items(tree, group_id, Some(focused_id));
            let Some(cur_idx) = find_focused_item_index(tree, &items, focused_id) else {
                return GroupKeyOutcome::Declined;
            };
            let target_idx = if key.code == KeyCode::Home {
                0
            } else {
                items.len().saturating_sub(1)
            };
            if target_idx == cur_idx {
                return GroupKeyOutcome::Declined;
            }
            if let Some(target) = resolve_item(tree, items[target_idx], Some(focused_id))
                && target != focused_id
            {
                let scrolled = reveal_in_ancestor_scroll_views(tree, target);
                return GroupKeyOutcome::Moved { target, scrolled };
            }
            return GroupKeyOutcome::Declined;
        }

        let dir: Option<isize> = match (group.axis, key.code) {
            (FocusGroupAxis::Horizontal, KeyCode::Left)
            | (FocusGroupAxis::Vertical, KeyCode::Up) => Some(-1),
            (FocusGroupAxis::Horizontal, KeyCode::Right)
            | (FocusGroupAxis::Vertical, KeyCode::Down) => Some(1),
            _ => None,
        };

        if let Some(delta) = dir {
            if editor_empty == Some(false) {
                return GroupKeyOutcome::Declined;
            }
            let items = collect_group_items(tree, group_id, Some(focused_id));
            let Some(cur_idx) = find_focused_item_index(tree, &items, focused_id) else {
                return GroupKeyOutcome::Declined;
            };
            let next_idx = if delta < 0 {
                if cur_idx > 0 {
                    Some(cur_idx - 1)
                } else if group.wrap && items.len() > 1 {
                    Some(items.len() - 1)
                } else {
                    None
                }
            } else if cur_idx + 1 < items.len() {
                Some(cur_idx + 1)
            } else if group.wrap && items.len() > 1 {
                Some(0)
            } else {
                None
            };
            if let Some(next_idx) = next_idx
                && let Some(target) = resolve_item(tree, items[next_idx], Some(focused_id))
                && target != focused_id
            {
                let scrolled = reveal_in_ancestor_scroll_views(tree, target);
                return GroupKeyOutcome::Moved { target, scrolled };
            }
            return GroupKeyOutcome::Declined;
        }
    }

    // 2. Type-to-search on the nearest group with search_key
    if let Some(ref search_key) = group.search_key
        && !*seen_search_group
    {
        if let Some(text_bytes) = extract_printable_key_text(key) {
            *seen_search_group = true;
            if let Ok(text) = std::str::from_utf8(&text_bytes)
                && let Some(target) =
                    forward_to_search_target(tree, focused_id, search_key, text, false, key_ctx)
            {
                return GroupKeyOutcome::ForwardedSearch { target };
            }
            return GroupKeyOutcome::Declined;
        }

        let paste_source = key_ctx
            .keymap
            .matches(key)
            .into_iter()
            .find_map(|m| match m.action {
                Action::Paste => Some(crate::clipboard::PasteSource::Clipboard),
                Action::PasteFromSelection => Some(crate::clipboard::PasteSource::PrimarySelection),
                _ => None,
            });
        if let Some(source) = paste_source {
            *seen_search_group = true;
            if let Some(text) = crate::ui::router::read_paste_source(
                source,
                key_ctx.clipboard,
                key_ctx.clipboard_config,
            ) && let Some(target) =
                forward_to_search_target(tree, focused_id, search_key, &text, true, key_ctx)
            {
                return GroupKeyOutcome::ForwardedSearch { target };
            }
            return GroupKeyOutcome::Declined;
        }
    }

    GroupKeyOutcome::Declined
}

/// Forward unhandled text (from `HostEvent::Text` / `TestBackend::send_text` / IME commit)
/// to the nearest ancestor focus group's `search_key`.
pub(crate) fn forward_text_to_nearest_search(
    tree: &mut NodeTree,
    focused_id: NodeId,
    text: &str,
    key_ctx: &mut KeyCtx<'_>,
) -> Option<NodeId> {
    if text.is_empty() || !tree.has_focus_groups() || !tree.is_valid(focused_id) {
        return None;
    }
    let search_key = nearest_search_key(tree, focused_id)?;
    forward_to_search_target(tree, focused_id, &search_key, text, false, key_ctx)
}

/// Forward unhandled paste to `group_id`'s `search_key` if it is the nearest group with one.
pub(crate) fn forward_paste_for_group(
    tree: &mut NodeTree,
    group_id: NodeId,
    focused_id: NodeId,
    text: &str,
    key_ctx: &mut KeyCtx<'_>,
    seen_search_group: &mut bool,
) -> Option<NodeId> {
    if text.is_empty() || *seen_search_group {
        return None;
    }
    let search_key = tree.focus_group(group_id)?.search_key.clone()?;
    *seen_search_group = true;
    forward_to_search_target(tree, focused_id, &search_key, text, true, key_ctx)
}

fn nearest_search_key(tree: &NodeTree, focused_id: NodeId) -> Option<Key> {
    let mut cur = tree.node(focused_id).parent;
    while let Some(pid) = cur {
        if !tree.is_valid(pid) {
            break;
        }
        let node = tree.node(pid);
        if node.inert || node.portal_suppressed || node.focus_scope() == FocusScope::Exclude {
            break;
        }
        if let Some(group) = tree.focus_group(pid)
            && let Some(ref key) = group.search_key
        {
            return Some(key.clone());
        }
        if node.focus_scope() == FocusScope::Contain {
            break;
        }
        cur = node.parent;
    }
    None
}

fn forward_to_search_target(
    tree: &mut NodeTree,
    focused_id: NodeId,
    search_key: &Key,
    text: &str,
    is_paste: bool,
    key_ctx: &mut KeyCtx<'_>,
) -> Option<NodeId> {
    let capture = tree.top_capturing_overlay().map(|overlay| overlay.id);
    let keyed = focus_service::keyed_node(tree, search_key, capture)?;
    let target = focus_service::focus_target_for_keyed_node(tree, keyed)?;
    if target == focused_id || !tree.is_valid(target) || !tree.node(target).is_focusable() {
        return None;
    }
    if let Some(capture_id) = capture
        && !tree.is_descendant(capture_id, target)
    {
        return None;
    }

    let handled = if is_paste {
        keyboard::dispatch_append_paste(tree, target, text, key_ctx)
    } else {
        keyboard::dispatch_append_text(tree, target, text, key_ctx)
    };
    if !handled {
        return None;
    }
    reveal_in_ancestor_scroll_views(tree, target);
    Some(target)
}

/// Reveal `target_id` inside every ancestor `ScrollView`, scrolling both vertically and
/// horizontally as needed. Returns `true` if any `ScrollView` changed its scroll offset.
pub(crate) fn reveal_in_ancestor_scroll_views(tree: &mut NodeTree, target_id: NodeId) -> bool {
    if !tree.is_valid(target_id) {
        return false;
    }
    let mut item_rect = tree.node(target_id).rect;
    let mut cur = tree.node(target_id).parent;
    let mut any_scrolled = false;

    while let Some(pid) = cur {
        if !tree.is_valid(pid) {
            break;
        }
        let parent = tree.node(pid).parent;
        if matches!(&tree.node(pid).kind, NodeKind::ScrollView(_)) {
            let (scrolled, dx, dy) = reveal_rect_in_scroll_view(tree, pid, item_rect);
            if scrolled {
                any_scrolled = true;
            }
            if dx != 0 {
                item_rect.x = (i64::from(item_rect.x) + dx)
                    .clamp(i64::from(i16::MIN), i64::from(i16::MAX))
                    as i16;
            }
            if dy != 0 {
                item_rect.y = (i64::from(item_rect.y) + dy)
                    .clamp(i64::from(i16::MIN), i64::from(i16::MAX))
                    as i16;
            }
        }
        cur = parent;
    }

    any_scrolled
}

fn reveal_rect_in_scroll_view(
    tree: &mut NodeTree,
    sv_id: NodeId,
    item: crate::style::Rect,
) -> (bool, i64, i64) {
    let mut scrolled = false;
    let mut dy: i64 = 0;
    let mut dx: i64 = 0;

    let v_plan = {
        let node = tree.node(sv_id);
        let NodeKind::ScrollView(sv) = &node.kind else {
            return (false, 0, 0);
        };
        if sv.axis.vertical_enabled() && sv.viewport_height > 0 && sv.max_offset > 0 {
            let inner = node.rect.inner(sv.props.border, sv.props.padding);
            let top = i32::from(inner.y) + i32::from(sv.show_scroll_indicators && sv.top_indicator);
            let item_top =
                (sv.scroll_offset as i64 + i64::from(item.y) - i64::from(top)).max(0) as usize;
            let item_h = usize::from(item.h).max(1);
            let item_bottom = item_top.saturating_add(item_h);
            let (total, viewport_h) = (sv.content_height, usize::from(sv.viewport_height));

            let mut next = compute_vertical_reveal_offset(
                sv.offset,
                item_top,
                item_bottom,
                total,
                viewport_h,
                sv.max_offset,
                sv.show_scroll_indicators,
            );
            // Re-check once in case scrolling introduced a scroll indicator row.
            next = compute_vertical_reveal_offset(
                next,
                item_top,
                item_bottom,
                total,
                viewport_h,
                sv.max_offset,
                sv.show_scroll_indicators,
            );
            let next = normalize_input_offset(
                sv.offset,
                next.min(sv.max_offset),
                total,
                viewport_h,
                sv.show_scroll_indicators,
            );
            let layout_offset = sv.scroll_offset;
            let changed = next != sv.offset;
            let window =
                calc_scroll_view_window(next, total, viewport_h, sv.show_scroll_indicators);
            Some((
                changed,
                next,
                layout_offset,
                ScrollMetrics {
                    len: total,
                    visible: window.visible_rows,
                    max_offset: sv.max_offset,
                },
            ))
        } else {
            None
        }
    };

    if let Some((changed, next, layout_offset, metrics)) = v_plan {
        dy = layout_offset as i64 - next as i64;
        if changed {
            commit_scroll_view_vertical_offset(tree, sv_id, next, metrics);
            scrolled = true;
        }
    }

    let node = tree.node_mut(sv_id);
    let inner = match &node.kind {
        NodeKind::ScrollView(sv) => node.rect.inner(sv.props.border, sv.props.padding),
        _ => return (scrolled, dx, dy),
    };
    if let NodeKind::ScrollView(sv) = &mut node.kind
        && sv.axis.horizontal_enabled()
        && sv.h_max_offset > 0
        && sv.viewport_width > 0
    {
        let item_left = (i64::from(sv.h_scroll_offset) + i64::from(item.x) - i64::from(inner.x))
            .max(0) as usize;
        let item_w = usize::from(item.w).max(1);
        let item_right = item_left.saturating_add(item_w);
        let view_w = usize::from(sv.viewport_width);
        let next = if item_left < sv.h_offset {
            item_left
        } else if item_right > sv.h_offset.saturating_add(view_w) {
            if item_w <= view_w {
                item_right.saturating_sub(view_w)
            } else {
                item_left
            }
        } else {
            sv.h_offset
        }
        .min(sv.h_max_offset);
        dx = i64::from(sv.h_scroll_offset) - next as i64;
        if next != sv.h_offset {
            sv.h_offset = next;
            sv.h_scroll_override = Some(next);
            sv.h_scroll_handler_dirty = true;
            scrolled = true;
        }
    }

    (scrolled, dx, dy)
}

fn compute_vertical_reveal_offset(
    current: usize,
    item_top: usize,
    item_bottom: usize,
    total: usize,
    viewport_h: usize,
    max_offset: usize,
    show_indicators: bool,
) -> usize {
    let window = calc_scroll_view_window(current, total, viewport_h, show_indicators);
    let visible = window.visible_rows.max(1);
    let item_h = item_bottom.saturating_sub(item_top);
    let next = if item_top < current {
        item_top
    } else if item_bottom > current.saturating_add(visible) {
        if item_h <= visible {
            item_bottom.saturating_sub(visible)
        } else {
            item_top
        }
    } else {
        current
    };
    next.min(max_offset)
}

fn commit_scroll_view_vertical_offset(
    tree: &mut NodeTree,
    node_id: NodeId,
    next: usize,
    metrics: ScrollMetrics,
) {
    let node = tree.node_mut(node_id);
    let key = node.key.clone();
    let NodeKind::ScrollView(sv) = &mut node.kind else {
        return;
    };
    sv.smooth_scroll.cancel_at(next);
    sv.cancelled_scroll_target = sv.scroll_target.clone();
    sv.cancelled_reveal_target = sv.reveal_target;
    sv.offset = next;
    sv.scroll_override = Some(next);
    sv.scroll_handler_dirty = true;
    let (on_scroll, on_scroll_to) = (sv.on_scroll.clone(), sv.on_scroll_to.clone());
    if let Some(key) = key {
        tree.scroll_input_offset_by_key.insert(key, next);
    }

    if let Some(cb) = on_scroll_to {
        cb.emit(next);
    } else if let Some(cb) = on_scroll {
        cb.emit(ScrollEvent {
            offset: next,
            metrics,
            source_line: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::app::FocusPolicy;
    use crate::core::component::{Component, Context, Update};
    use crate::core::element::{Element, IntoElement};
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::core::focus_group::FocusGroup;
    use crate::style::{Length, Rect};
    use crate::test_backend::TestBackend;
    use crate::widgets::{Button, HStack, SearchItem, SearchPalette};

    struct BurstSearchApp;

    impl Component for BurstSearchApp {
        type Message = Arc<str>;
        type Properties = ();
        type State = String;

        fn create_state(&self, _: &()) -> String {
            String::new()
        }

        fn update(&mut self, msg: Arc<str>, ctx: &mut Context<Self>) -> Update {
            ctx.state = msg.to_string();
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            HStack::new()
                .height(Length::Px(6))
                .child(Button::new("Provider").key("provider"))
                .child(
                    SearchPalette::new()
                        .input_key("search")
                        .list_focusable(false)
                        .items([SearchItem::new("Alpha", "a"), SearchItem::new("Beta", "b")])
                        .on_query_change(ctx.link().callback(|q: Arc<str>| q)),
                )
                .focus_group(FocusGroup::horizontal().search_key("search"))
        }
    }

    #[test]
    fn queued_key_burst_without_intervening_render_keeps_first_character() {
        let mut backend = TestBackend::new_with_app(
            crate::App::new().focus_policy(FocusPolicy::Auto),
            BurstSearchApp,
            (),
        );
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 50,
            h: 8,
        });
        backend.render();
        assert_eq!(
            backend.focused_key().map(ToString::to_string).as_deref(),
            Some("provider")
        );

        // Dispatch a burst of three keys directly through the runner before any
        // message pump or re-render runs.
        for ch in ['a', 'l', 'p'] {
            let result = backend
                .runner
                .dispatch_layered_key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE));
            assert!(result.consumed, "key '{ch}' should be consumed");
        }
        backend.pump().unwrap();
        backend.render();

        assert_eq!(
            backend.focused_key().map(ToString::to_string).as_deref(),
            Some("search")
        );
        assert_eq!(backend.state(), "alp");
    }
}
