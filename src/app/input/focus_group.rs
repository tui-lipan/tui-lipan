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

type OwnedKey = (Option<NodeId>, Key);

/// Remembers the last focused item of each [`FocusGroup`](crate::FocusGroup).
#[derive(Clone, Default)]
pub(crate) struct FocusGroupMemory {
    by_node: FxHashMap<NodeId, RememberedItem>,
    by_key: std::collections::VecDeque<(OwnedKey, RememberedItem)>,
}

impl FocusGroupMemory {
    pub(crate) fn is_empty(&self) -> bool {
        self.by_node.is_empty() && self.by_key.is_empty()
    }

    pub(crate) fn prune(&mut self, tree: &NodeTree) {
        self.by_node
            .retain(|id, _| tree.focus_group(*id).is_some_and(|g| g.remember));
        self.by_key
            .retain(|((owner, _), _)| owner.is_none_or(|id| tree.is_valid(id)));
    }

    fn get(&self, tree: &NodeTree, group_id: NodeId) -> Option<&RememberedItem> {
        self.by_node.get(&group_id).or_else(|| {
            let node = tree.node(group_id);
            let key = node.key.as_ref()?;
            self.by_key
                .iter()
                .find(|((owner, k), _)| *owner == node.parent && k == key)
                .map(|(_, item)| item)
        })
    }

    pub(crate) fn forget(&mut self, group: NodeId, owner: Option<NodeId>, key: Option<&Key>) {
        self.by_node.remove(&group);
        self.by_key
            .retain(|((parent, k), _)| *parent != owner || Some(k) != key);
    }

    fn remember(
        &mut self,
        group: NodeId,
        owner: Option<NodeId>,
        key: Option<Key>,
        item: RememberedItem,
    ) {
        // Only a stable key can survive unmounting. Keep recent siblings for remounts.
        const LIMIT: usize = 128;
        if let Some(key) = key {
            let identity = (owner, key);
            if self.by_key.front().is_some_and(|(id, _)| *id == identity) {
                self.by_key.pop_front();
            } else {
                self.by_key.retain(|(id, _)| *id != identity);
            }
            self.by_key.push_front((identity, item.clone()));
            self.by_key.truncate(LIMIT);
        }
        self.by_node.insert(group, item);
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
            if tree.focus_group(nid).is_some_and(|g| g.remember) {
                let item_key = tree.node(direct_item).key.clone();
                let remembered = RememberedItem {
                    item_key,
                    item_id: direct_item,
                    leaf_key: leaf_key.clone(),
                };
                records.push((nid, node.key.clone(), remembered));
            }
            direct_item = nid;
        }
        if node.focus_scope() == FocusScope::Contain {
            break;
        }
        cur = node.parent;
    }

    for (group_id, group_key, remembered) in records {
        let owner = tree.node(group_id).parent;
        tree.focus_group_memory
            .remember(group_id, owner, group_key, remembered);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupItem {
    Widget(NodeId),
    Group(NodeId),
    Gap {
        scroll: NodeId,
        first: usize,
        last: usize,
    },
}

impl GroupItem {
    fn node_id(self) -> NodeId {
        match self {
            Self::Widget(id) | Self::Group(id) => id,
            Self::Gap { scroll, .. } => scroll,
        }
    }
}

/// A transient request seen only during the layout that brings a group item into view.
#[derive(Clone, Debug)]
pub(crate) enum FocusSeek {
    Row {
        group: NodeId,
        scroll: NodeId,
        index: usize,
        backwards: bool,
    },
    Key {
        group: NodeId,
        key: Key,
    },
}

/// Logical row numbers for the mounted children of a virtualized scroll view.
#[derive(Clone)]
pub(crate) struct FocusRows {
    pub indices: Vec<usize>,
    pub count: usize,
}

pub(crate) fn aligned_group(
    tree: &NodeTree,
    id: NodeId,
    axis: crate::widgets::ScrollAxis,
) -> Option<NodeId> {
    if !tree.has_focus_groups() {
        return None;
    }
    let mut cur = Some(id);
    while let Some(nid) = cur {
        let node = tree.node(nid);
        if node.inert || node.portal_suppressed || node.focus_scope() == FocusScope::Exclude {
            break;
        }
        if let Some(group) = tree.focus_group(nid) {
            let aligned = match group.axis {
                FocusGroupAxis::Vertical => axis.vertical_enabled(),
                FocusGroupAxis::Horizontal => axis.horizontal_enabled(),
            };
            return aligned.then_some(nid);
        }
        if node.focus_scope() == FocusScope::Contain {
            break;
        }
        cur = node.parent;
    }
    None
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
    collect_children(tree, group_id, focused, &mut out, false);
    out
}

fn collect_children(
    tree: &NodeTree,
    parent_id: NodeId,
    focused: Option<NodeId>,
    out: &mut Vec<GroupItem>,
    navigation: bool,
) {
    let node = tree.node(parent_id);
    let skip_hidden_local = tree.hidden_local_popover_content(parent_id, focused);
    let start = out.len();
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
            } else if child.is_focusable() && matches!(child.kind, NodeKind::ScrollView(_)) {
                out.push(GroupItem::Widget(cid));
            }
            continue;
        }
        if child.is_focusable() {
            out.push(GroupItem::Widget(cid));
        }
        collect_children(tree, cid, focused, out, navigation);
    }
    // A scroll view contributes gaps in tree order only when it contains
    // navigable items. A plain transcript retains its own scroll keys.
    if navigation
        && start < out.len()
        && let NodeKind::ScrollView(sv) = &node.kind
        && let Some(rows) = &sv.focus_rows
        && let (Some(&first), Some(&last)) = (rows.indices.first(), rows.indices.last())
    {
        if first > 0 {
            out.insert(
                start,
                GroupItem::Gap {
                    scroll: parent_id,
                    first: 0,
                    last: first - 1,
                },
            );
        }
        if last + 1 < rows.count {
            out.push(GroupItem::Gap {
                scroll: parent_id,
                first: last + 1,
                last: rows.count - 1,
            });
        }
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
        if (child.is_focusable()
            && (!child.has_focus_group || matches!(child.kind, NodeKind::ScrollView(_))))
            || group_has_any_item(tree, cid, focused)
        {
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
        // Two mounted instances may use the same local container key.
        if let Some(&item) = items.iter().find(|item| {
            item.node_id() == rem.item_id && tree.node(rem.item_id).key == rem.item_key
        }) {
            return resolve_item(tree, item, focused);
        }
        if let Some(ref item_key) = rem.item_key {
            for &item in &items {
                if tree.node(item.node_id()).key.as_ref() == Some(item_key) {
                    return resolve_item(tree, item, focused);
                }
            }
        } else if let Some(ref leaf_key) = rem.leaf_key {
            for &item in &items {
                if let GroupItem::Group(gid) = item
                    && find_key_descendant_in_group(tree, gid, leaf_key, focused).is_some()
                {
                    return resolve_group_entry(tree, gid, focused);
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
        GroupItem::Gap { .. } => None,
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
        GroupItem::Gap { .. } => false,
    })
}

/// Entering a group may need a second layout for an unmounted preferred key.
/// Only consider groups being entered, never redirect an arrow within a group.
pub(crate) fn entry_seek(
    tree: &NodeTree,
    before: Option<NodeId>,
    target: NodeId,
) -> Option<FocusSeek> {
    let mut cur = tree.node(target).parent;
    while let Some(id) = cur {
        if before.is_some_and(|old| tree.is_descendant(id, old)) {
            break;
        }
        let node = tree.node(id);
        if let Some(group) = tree.focus_group(id)
            && group.single_tab_stop
            && let Some(key) = group.current_key.as_ref().or_else(|| {
                if !group.remember {
                    return None;
                }
                tree.focus_group_memory.get(tree, id)?.item_key.as_ref()
            })
            && !node_matches_key_below(tree, id, target, key)
            && resolve_group_entry(tree, id, before) == Some(target)
        {
            return Some(FocusSeek::Key {
                group: id,
                key: key.clone(),
            });
        }
        if node.focus_scope() != FocusScope::None {
            break;
        }
        cur = node.parent;
    }
    None
}

/// Resolve the requested row in the new tree, skipping disabled and decorative rows.
pub(crate) fn landed_item(
    tree: &NodeTree,
    group: NodeId,
    scroll: NodeId,
    index: usize,
    backwards: bool,
) -> Option<(NodeId, NodeId)> {
    let node = tree.node(scroll);
    let NodeKind::ScrollView(sv) = &node.kind else {
        return None;
    };
    let items = collect_group_items(tree, group, None);
    let mut ordered = items.into_iter();
    while let Some(item) = if backwards {
        ordered.next_back()
    } else {
        ordered.next()
    } {
        let id = item.node_id();
        let Some(slot) = node
            .children
            .iter()
            .position(|&child| tree.is_descendant(child, id))
        else {
            continue;
        };
        let row = sv
            .focus_rows
            .as_ref()
            .map_or(slot, |rows| rows.indices[slot]);
        if (backwards && row <= index) || (!backwards && row >= index) {
            return Some((resolve_item(tree, item, None)?, id));
        }
    }
    None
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
    Pending,
    Moved {
        target: NodeId,
        item: NodeId,
        scrolled: bool,
    },
    ForwardedSearch {
        target: NodeId,
    },
}

/// Report the group's direct item, even when focus landed inside a nested group.
pub(crate) fn report_move(tree: &NodeTree, group: NodeId, item: NodeId) {
    if let Some(callback) = tree.focus_group(group).and_then(|g| g.on_move.as_ref())
        && let Some(key) = &tree.node(item).key
    {
        callback.emit(key.clone());
    }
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
        let boundary = matches!(key.code, KeyCode::Home | KeyCode::End);
        let along_axis = matches!(
            (group.axis, key.code),
            (FocusGroupAxis::Horizontal, KeyCode::Left | KeyCode::Right)
                | (FocusGroupAxis::Vertical, KeyCode::Up | KeyCode::Down)
        );
        if boundary || along_axis {
            if boundary && std::mem::replace(seen_home_end_group, true) {
                return GroupKeyOutcome::Declined;
            }
            if focused_text_editor_empty(tree, focused_id).is_some_and(|empty| boundary || !empty) {
                return GroupKeyOutcome::Declined;
            }
            let mut items = Vec::new();
            collect_children(tree, group_id, Some(focused_id), &mut items, true);
            let Some(current) = find_focused_item_index(tree, &items, focused_id) else {
                return GroupKeyOutcome::Declined;
            };
            let last = items.len() - 1;
            // End searches from the tail towards the start, Home from the head.
            let backwards = matches!(key.code, KeyCode::Left | KeyCode::Up | KeyCode::End);
            let next = if boundary {
                if backwards { last } else { 0 }
            } else if backwards && current > 0 {
                current - 1
            } else if !backwards && current < last {
                current + 1
            } else if group.wrap {
                if backwards { last } else { 0 }
            } else {
                return GroupKeyOutcome::Declined;
            };
            if next == current {
                return GroupKeyOutcome::Declined;
            }
            if let GroupItem::Gap {
                scroll,
                first,
                last,
            } = items[next]
            {
                tree.focus_seek = Some(FocusSeek::Row {
                    group: group_id,
                    scroll,
                    index: if backwards { last } else { first },
                    backwards,
                });
                return GroupKeyOutcome::Pending;
            }
            if let Some(target) = resolve_item(tree, items[next], Some(focused_id))
                && target != focused_id
            {
                let scrolled = reveal_in_ancestor_scroll_views(tree, target);
                return GroupKeyOutcome::Moved {
                    target,
                    item: items[next].node_id(),
                    scrolled,
                };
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
            let text = crate::ui::router::read_paste_source(
                source,
                key_ctx.clipboard,
                key_ctx.clipboard_config,
            );
            if key_ctx
                .clipboard
                .paste_later(crate::clipboard::asking::Wanted::Source(source))
            {
                return GroupKeyOutcome::Pending;
            }
            if let Some(text) = text
                && let Some(target) =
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
