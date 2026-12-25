//! Semantic snapshot comparison shared by `lipan diff` and `lipan debug`.
//!
//! Controls with a unique `automation_id` stay paired across moves, reorders,
//! reparenting, renames and role changes. Anonymous controls and collection
//! rows are paired conservatively so unrelated items are not aliased.
//! Sensitive and masked values are redacted even if an input file contains raw
//! text.
use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Map, Value, json};

use super::validate::MAX_TREE_DEPTH;

pub(crate) const MAX_CHANGES: usize = 200;
pub(crate) const MAX_TEXT: usize = 512;
const MAX_ACTIONS_EMITTED: usize = 32;
pub(crate) const REDACTED: &str = "(redacted)";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary {
    pub total: usize,
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub resized: usize,
    pub moved: usize,
    pub omitted: usize,
    pub redacted: usize,
}

pub(crate) struct Changes {
    pub list: Vec<Value>,
    /// Changes left out of the list.
    pub omitted: usize,
    /// Controls without an automation ID that only changed place or size.
    pub moved: usize,
    /// Full change counts across emitted and omitted entries.
    pub summary: Summary,
}

impl Changes {
    pub(crate) fn has_changes(&self) -> bool {
        !self.list.is_empty() || self.omitted > 0 || self.moved > 0
    }
}

#[derive(Clone, Copy)]
struct NodeCtx<'t> {
    node: &'t Value,
    sensitive: bool,
    private: bool,
    parent_id: Option<&'t str>,
    in_item: bool,
}

fn children(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}

fn named(node: &Value) -> Option<&str> {
    node["name"].as_str().filter(|name| !name.is_empty())
}

fn automation_id(node: &Value) -> Option<&str> {
    node["automation_id"].as_str().filter(|id| !id.is_empty())
}

fn sensitivity(node: &Value) -> Option<&str> {
    node["value"].as_object()?.get("sensitivity")?.as_str()
}

fn is_item(role: Option<&str>) -> bool {
    matches!(
        role,
        Some(
            "row"
                | "list_item"
                | "tree_item"
                | "option"
                | "menu_item"
                | "tab"
                | "cell"
                | "grid_cell"
                | "column_header"
                | "row_header"
        )
    )
}

fn child_ctx<'t>(node: &'t Value, parent: Option<NodeCtx<'t>>) -> NodeCtx<'t> {
    let sens = sensitivity(node);
    let sensitive =
        parent.is_some_and(|p| p.sensitive) || sens.is_some_and(|s| s != "public" && s != "masked");
    let private = parent.is_some_and(|p| p.private) || sensitive || sens == Some("masked");
    NodeCtx {
        node,
        sensitive,
        private,
        parent_id: parent.and_then(|p| automation_id(p.node).or(p.parent_id)),
        in_item: parent.is_some_and(|p| p.in_item)
            || is_item(node["role"].as_str())
            || table_row_key(node).is_some(),
    }
}

fn has_sensitive_descendant(root: &Value) -> bool {
    let mut stack = vec![(root, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        if sensitivity(node).is_some_and(|s| s != "public" && s != "masked") {
            return true;
        }
        if depth < MAX_TREE_DEPTH {
            stack.extend(children(node).iter().map(|c| (c, depth + 1)));
        }
    }
    false
}

/// Shorten long text, marking the cut.
pub(crate) fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

/// Compare two semantic snapshots.
pub(crate) fn compare(before: &Value, after: &Value) -> Changes {
    let mut engine = Engine::new(before, after);
    engine.run();
    engine.finish()
}

struct Engine<'t> {
    before: &'t Value,
    after: &'t Value,
    before_unique: HashMap<&'t str, NodeCtx<'t>>,
    after_unique: HashMap<&'t str, NodeCtx<'t>>,
    unique_ids: HashSet<&'t str>,
    unique_order: Vec<&'t str>,
    visited_ids: HashSet<&'t str>,
    viewport_resized: bool,
    list: Vec<Value>,
    omitted: usize,
    moved: usize,
    summary: Summary,
}

impl<'t> Engine<'t> {
    fn new(before: &'t Value, after: &'t Value) -> Self {
        let (before_unique, before_dups, _) = index_ids(&before["root"]);
        let (after_unique, after_dups, after_order) = index_ids(&after["root"]);

        let mut unique_ids = HashSet::new();
        let mut unique_order = Vec::new();
        for id in after_order {
            if !before_dups.contains(id)
                && !after_dups.contains(id)
                && before_unique.contains_key(id)
                && unique_ids.insert(id)
            {
                unique_order.push(id);
            }
        }
        Self {
            before,
            after,
            before_unique,
            after_unique,
            unique_ids,
            unique_order,
            visited_ids: HashSet::new(),
            viewport_resized: before["viewport"] != after["viewport"],
            list: Vec::new(),
            omitted: 0,
            moved: 0,
            summary: Summary::default(),
        }
    }

    fn run(&mut self) {
        if self.viewport_resized {
            self.record(
                "resized",
                json!({
                    "change": "resized",
                    "before": self.before["viewport"],
                    "after": self.after["viewport"],
                }),
                false,
            );
        }

        let (mut removed, mut added) = (Vec::new(), Vec::new());
        self.nodes(
            child_ctx(&self.before["root"], None),
            child_ctx(&self.after["root"], None),
            0,
            &mut removed,
            &mut added,
        );

        // Compare unique-ID controls that moved under a different parent/wrapper.
        for id in self.unique_order.clone() {
            if !self.visited_ids.contains(id) {
                self.nodes(
                    self.before_unique[id],
                    self.after_unique[id],
                    0,
                    &mut removed,
                    &mut added,
                );
            }
        }

        // A modal can introduce anonymous wrappers around the same panel.
        // Never pair labels across ID boundaries or unrelated collection items.
        let key = |ctx: NodeCtx<'t>| {
            if ctx.in_item || automation_id(ctx.node).is_some() {
                return None;
            }
            Some((ctx.parent_id, ctx.node["role"].as_str(), named(ctx.node)?))
        };
        let mut free: HashMap<_, VecDeque<usize>> = HashMap::new();
        for (i, ctx) in added.iter().enumerate() {
            if let Some(k) = key(*ctx) {
                free.entry(k).or_default().push_back(i);
            }
        }
        let mut kept = vec![false; added.len()];
        for ctx in removed {
            match key(ctx).and_then(|k| free.get_mut(&k)?.pop_front()) {
                Some(i) => {
                    kept[i] = true;
                    self.fields(ctx, added[i]);
                }
                None => self.whole("removed", ctx),
            }
        }
        for (ctx, kept) in added.into_iter().zip(kept) {
            if !kept {
                self.whole("added", ctx);
            }
        }
    }

    fn finish(mut self) -> Changes {
        self.summary.moved = self.moved;
        self.summary.omitted = self.omitted;
        Changes {
            list: self.list,
            omitted: self.omitted,
            moved: self.moved,
            summary: self.summary,
        }
    }

    fn record(&mut self, kind: &str, change: Value, redacted: bool) {
        self.summary.total += 1;
        match kind {
            "added" => self.summary.added += 1,
            "removed" => self.summary.removed += 1,
            "changed" => self.summary.changed += 1,
            "resized" => self.summary.resized += 1,
            _ => {}
        }
        self.summary.redacted += usize::from(redacted);
        if self.list.len() < MAX_CHANGES {
            self.list.push(change);
        } else {
            self.omitted += 1;
        }
    }

    fn nodes(
        &mut self,
        before: NodeCtx<'t>,
        after: NodeCtx<'t>,
        depth: usize,
        removed: &mut Vec<NodeCtx<'t>>,
        added: &mut Vec<NodeCtx<'t>>,
    ) {
        if let Some(id) = automation_id(before.node)
            && automation_id(after.node) == Some(id)
            && self.unique_ids.contains(id)
            && !self.visited_ids.insert(id)
        {
            return;
        }
        self.fields(before, after);
        if depth >= MAX_TREE_DEPTH {
            return;
        }

        let (b_children, a_children) = (children(before.node), children(after.node));
        if b_children.is_empty() && a_children.is_empty() {
            return;
        }

        let state = pair_siblings(
            before.node["role"].as_str(),
            b_children,
            a_children,
            &self.unique_ids,
        );
        for (b_index, node) in b_children.iter().enumerate() {
            let b_ctx = child_ctx(node, Some(before));
            match state.partners[b_index] {
                Some(a_index) => {
                    let a_ctx = child_ctx(&a_children[a_index], Some(after));
                    self.nodes(b_ctx, a_ctx, depth + 1, removed, added);
                }
                None if state.b_deferred[b_index] => {}
                None => flatten(b_ctx, depth + 1, &self.unique_ids, removed),
            }
        }
        for (a_index, node) in a_children.iter().enumerate() {
            if !state.taken[a_index] && !state.a_deferred[a_index] {
                flatten(
                    child_ctx(node, Some(after)),
                    depth + 1,
                    &self.unique_ids,
                    added,
                );
            }
        }
    }

    fn fields(&mut self, before: NodeCtx<'t>, after: NodeCtx<'t>) {
        let (fields, redacted) = diff_fields(before, after);
        if fields.is_empty() {
            return;
        }
        if self.viewport_resized
            && after.node["role"] == "application"
            && after.node["automation_id"].is_null()
            && fields.len() == 1
            && fields.contains_key("bounds")
            && before.node["bounds"] == self.before["viewport"]
            && after.node["bounds"] == self.after["viewport"]
        {
            return;
        }
        let only_layout_shift = fields
            .keys()
            .all(|k| matches!(k.as_str(), "bounds" | "clipped_bounds"))
            && clipping_unchanged(before.node, after.node);
        if only_layout_shift && after.node["automation_id"].is_null() {
            self.moved += 1;
            return;
        }

        let mut entry = json!({
            "change": "changed",
            "id": after.node["automation_id"],
            "role": after.node["role"],
            "name": text(&after.node["name"]),
            "fields": fields,
        });
        if redacted {
            entry["redacted"] = true.into();
        }
        self.record("changed", entry, redacted);
    }

    fn whole(&mut self, change: &str, ctx: NodeCtx<'t>) {
        let value = if ctx.private {
            let has_data = !ctx.node["value"].is_null()
                || !ctx.node["text"].is_null()
                || !ctx.node["range"].is_null();
            if has_data {
                Value::from(REDACTED)
            } else {
                Value::Null
            }
        } else {
            text(&ctx.node["value"]["text"])
        };
        let mut entry = json!({
            "change": change,
            "id": ctx.node["automation_id"],
            "role": ctx.node["role"],
            "name": text(&ctx.node["name"]),
            "value": value,
        });
        if ctx.private {
            entry["redacted"] = true.into();
        }
        self.record(change, entry, ctx.private);
    }
}

struct PairState {
    partners: Vec<Option<usize>>,
    taken: Vec<bool>,
    b_deferred: Vec<bool>,
    a_deferred: Vec<bool>,
}

fn pair_siblings<'t>(
    parent_role: Option<&str>,
    before: &'t [Value],
    after: &'t [Value],
    unique_ids: &HashSet<&'t str>,
) -> PairState {
    let mut state = PairState {
        partners: vec![None; before.len()],
        taken: vec![false; after.len()],
        b_deferred: vec![false; before.len()],
        a_deferred: vec![false; after.len()],
    };

    // Pass 0: Pair direct children sharing a unique automation_id; defer those
    // whose counterpart lives under another parent.
    let mut a_by_id = HashMap::new();
    for (a, node) in after.iter().enumerate() {
        if let Some(id) = automation_id(node)
            && unique_ids.contains(id)
        {
            a_by_id.insert(id, a);
        }
    }
    for (b, node) in before.iter().enumerate() {
        if let Some(id) = automation_id(node)
            && unique_ids.contains(id)
        {
            if let Some(&a) = a_by_id.get(id) {
                state.partners[b] = Some(a);
                state.taken[a] = true;
            } else {
                state.b_deferred[b] = true;
            }
        }
    }
    for (a, node) in after.iter().enumerate() {
        if !state.taken[a] && automation_id(node).is_some_and(|id| unique_ids.contains(id)) {
            state.a_deferred[a] = true;
        }
    }

    // Pass 1: Anonymous containers anchoring the same unique descendant ID.
    pair_pass(
        before,
        after,
        &mut state,
        |node| {
            let role = node["role"].as_str();
            if automation_id(node).is_some() || !matches!(role, Some("group" | "generic")) {
                return None;
            }
            Some((
                role,
                named(node),
                first_unique_descendant_id(node, unique_ids)?,
            ))
        },
        |_| {},
    );

    // Pass 2: Table rows/cells carrying an application row_id.
    pair_pass(
        before,
        after,
        &mut state,
        |node| {
            automation_id(node)
                .is_none()
                .then(|| table_row_key(node).map(|(r, c)| (node["role"].as_str(), r, c)))
                .flatten()
        },
        |_| {},
    );

    // Pass 3: Siblings matching by role, automation_id, own container name, and label.
    let mut label_matched_roles: HashSet<Option<&'t str>> = HashSet::new();
    pair_pass(
        before,
        after,
        &mut state,
        |node| {
            let role = node["role"].as_str();
            if table_row_key(node).is_some() {
                return None;
            }
            let own = matches!(role, Some("group" | "generic")).then(|| named(node));
            Some((role, automation_id(node), own, first_label(node, 0)?))
        },
        |node| {
            label_matched_roles.insert(node["role"].as_str());
        },
    );

    // Pass 4: Conservative same-parent fallback for remaining anonymous siblings.
    if !matches!(
        parent_role,
        Some("table" | "list" | "tree" | "menu" | "tab_list" | "grid")
    ) {
        pair_pass(
            before,
            after,
            &mut state,
            |node| {
                if automation_id(node).is_some() || table_row_key(node).is_some() {
                    return None;
                }
                let role = node["role"].as_str();
                let item_role = is_item(role);
                let container = matches!(role, Some("group" | "generic"));
                if item_role || (container && label_matched_roles.contains(&role)) {
                    return None;
                }
                Some((role, container.then(|| named(node))))
            },
            |_| {},
        );
    }
    state
}

fn pair_pass<'t, K: Eq + std::hash::Hash>(
    before: &'t [Value],
    after: &'t [Value],
    state: &mut PairState,
    key: impl Fn(&'t Value) -> Option<K>,
    mut on_match: impl FnMut(&'t Value),
) {
    let mut free: HashMap<K, VecDeque<usize>> = HashMap::new();
    for (a, node) in after.iter().enumerate() {
        if !state.taken[a]
            && !state.a_deferred[a]
            && let Some(k) = key(node)
        {
            free.entry(k).or_default().push_back(a);
        }
    }
    for (b, node) in before.iter().enumerate() {
        if state.partners[b].is_none()
            && !state.b_deferred[b]
            && let Some(k) = key(node)
            && let Some(a) = free.get_mut(&k).and_then(VecDeque::pop_front)
        {
            state.partners[b] = Some(a);
            state.taken[a] = true;
            on_match(node);
        }
    }
}

fn index_ids<'t>(
    root: &'t Value,
) -> (
    HashMap<&'t str, NodeCtx<'t>>,
    HashSet<&'t str>,
    Vec<&'t str>,
) {
    let (mut map, mut dups, mut order) = (HashMap::new(), HashSet::new(), Vec::new());
    let mut stack = vec![(child_ctx(root, None), 0usize)];
    while let Some((ctx, depth)) = stack.pop() {
        if let Some(id) = automation_id(ctx.node) {
            if map.contains_key(id) {
                dups.insert(id);
            } else {
                map.insert(id, ctx);
                order.push(id);
            }
        }
        if depth < MAX_TREE_DEPTH {
            for child in children(ctx.node).iter().rev() {
                stack.push((child_ctx(child, Some(ctx)), depth + 1));
            }
        }
    }
    (map, dups, order)
}

/// Layout containers say nothing on their own. Their content does.
fn flatten<'t>(
    ctx: NodeCtx<'t>,
    depth: usize,
    unique_ids: &HashSet<&'t str>,
    list: &mut Vec<NodeCtx<'t>>,
) {
    if automation_id(ctx.node).is_some_and(|id| unique_ids.contains(id)) {
        return;
    }
    let plain = matches!(
        ctx.node["role"].as_str(),
        Some("group" | "generic" | "application" | "scroll_area" | "region" | "panel")
    );
    if !plain
        || automation_id(ctx.node).is_some()
        || named(ctx.node).is_some()
        || !ctx.node["value"].is_null()
        || !ctx.node["text"].is_null()
        || !ctx.node["range"].is_null()
        || ctx.node["focused"] == true
        || ctx.node["modal"] == true
        || ctx.node["actionable"] == true
    {
        list.push(ctx);
    }
    if depth < MAX_TREE_DEPTH {
        for child in children(ctx.node) {
            flatten(child_ctx(child, Some(ctx)), depth + 1, unique_ids, list);
        }
    }
}

fn first_unique_descendant_id<'t>(
    node: &'t Value,
    unique_ids: &HashSet<&'t str>,
) -> Option<&'t str> {
    let mut stack = vec![(node, 0usize)];
    while let Some((cur, depth)) = stack.pop() {
        if let Some(id) = automation_id(cur)
            && unique_ids.contains(id)
        {
            return Some(id);
        }
        if depth < MAX_TREE_DEPTH {
            for child in children(cur).iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    None
}

fn first_label(node: &Value, depth: usize) -> Option<&str> {
    named(node).or_else(|| {
        (depth < MAX_TREE_DEPTH)
            .then(|| {
                children(node)
                    .iter()
                    .find_map(|c| first_label(c, depth + 1))
            })
            .flatten()
    })
}

fn table_row_key(node: &Value) -> Option<(&str, Option<&str>)> {
    let table = node["table"].as_object()?;
    let row_id = table.get("row_id")?.as_str().filter(|s| !s.is_empty())?;
    let col_id = table
        .get("column_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    Some((row_id, col_id))
}

fn clipping_unchanged(before: &Value, after: &Value) -> bool {
    let clipped = |node: &Value| {
        let bounds = &node["bounds"];
        let clip = &node["clipped_bounds"];
        if !clip.is_object() || clip == bounds {
            return None;
        }
        let offset = |key: &str| {
            clip[key]
                .as_i64()
                .unwrap_or_default()
                .saturating_sub(bounds[key].as_i64().unwrap_or_default())
        };
        Some((
            offset("x"),
            offset("y"),
            clip["w"].as_u64(),
            clip["h"].as_u64(),
        ))
    };
    clipped(before) == clipped(after)
}

fn diff_fields(before_ctx: NodeCtx<'_>, after_ctx: NodeCtx<'_>) -> (Map<String, Value>, bool) {
    const STATES: [&str; 18] = [
        "role",
        "name",
        "live",
        "focused",
        "enabled",
        "read_only",
        "invalid",
        "busy",
        "modal",
        "selected",
        "expanded",
        "checked",
        "level",
        "in_view",
        "covered",
        "bounds",
        "actionable",
        "overlay_order",
    ];
    let (before, after) = (before_ctx.node, after_ctx.node);
    let any_private = before_ctx.private || after_ctx.private;
    let any_sensitive = before_ctx.sensitive
        || after_ctx.sensitive
        || (before["invalid"] == true && has_sensitive_descendant(before))
        || (after["invalid"] == true && has_sensitive_descendant(after));

    let mut fields = Map::new();
    let mut redacted = false;
    let mut add = |key: &str, old: Value, new: Value, hide: bool| {
        if hide {
            fields.insert(key.into(), json!({"before": REDACTED, "after": REDACTED}));
            redacted = true;
        } else if old != new {
            fields.insert(key.into(), json!({"before": old, "after": new}));
        }
    };

    for key in STATES {
        if key == "covered" {
            // Snapshots from 0.60 and earlier have no such key.
            let covered = |node: &Value| Value::Bool(node[key] == true);
            add(key, covered(before), covered(after), false);
            continue;
        }
        if before[key] != after[key] {
            let (old, new) = changed_text(&before[key], &after[key]);
            add(key, old, new, false);
        }
    }
    if before["description"] != after["description"] {
        let (old, new) = if any_sensitive {
            (Value::Null, Value::Null)
        } else {
            changed_text(&before["description"], &after["description"])
        };
        add("description", old, new, any_sensitive);
    }
    if before["clipped_bounds"] != after["clipped_bounds"]
        && (before["clipped_bounds"] != before["bounds"]
            || after["clipped_bounds"] != after["bounds"]
            || before["bounds"] == after["bounds"])
    {
        add(
            "clipped_bounds",
            before["clipped_bounds"].clone(),
            after["clipped_bounds"].clone(),
            false,
        );
    }
    if before["actions"] != after["actions"] {
        add(
            "actions",
            bounded_actions(&before["actions"]),
            bounded_actions(&after["actions"]),
            false,
        );
    }
    if before["value"]["sensitivity"] != after["value"]["sensitivity"] {
        add(
            "value_sensitivity",
            before["value"]["sensitivity"].clone(),
            after["value"]["sensitivity"].clone(),
            false,
        );
    }

    let values = (&before["value"]["text"], &after["value"]["text"]);
    if values.0 != values.1 {
        let (old, new) = if any_private {
            (Value::Null, Value::Null)
        } else {
            changed_text(values.0, values.1)
        };
        add("value", old, new, any_private);
    } else if !lines(before).eq(lines(after)) {
        let (old, new) = if any_private {
            (Value::Null, Value::Null)
        } else {
            changed_lines(before, after)
        };
        add("text", old, new, any_private);
    }
    if before["range"]["value"] != after["range"]["value"] {
        add(
            "number",
            before["range"]["value"].clone(),
            after["range"]["value"].clone(),
            any_private,
        );
    }
    for key in ["caret", "selection_anchor"] {
        if before["text"][key] != after["text"][key] {
            add(
                key,
                before["text"][key].clone(),
                after["text"][key].clone(),
                any_private,
            );
        }
    }
    drop(add);

    if before["table"] != after["table"] {
        let (old, new, table_redacted) = diff_table(&before["table"], &after["table"], any_private);
        redacted |= table_redacted;
        if old != new || table_redacted {
            fields.insert("table".into(), json!({"before": old, "after": new}));
        }
    }
    (fields, redacted)
}

fn diff_table(before: &Value, after: &Value, private: bool) -> (Value, Value, bool) {
    if !private {
        return (before.clone(), after.clone(), false);
    }
    let sanitize = |value: &Value| -> (Value, bool) {
        let Some(obj) = value.as_object() else {
            return (value.clone(), false);
        };
        let mut out = obj.clone();
        let mut touched = false;
        for key in ["row_id", "column_id"] {
            if out.get(key).is_some_and(|v| !v.is_null()) {
                out.insert(key.into(), Value::from(REDACTED));
                touched = true;
            }
        }
        (Value::Object(out), touched)
    };
    let (b, b_red) = sanitize(before);
    let (a, a_red) = sanitize(after);
    (b, a, b_red || a_red)
}

fn bounded_actions(value: &Value) -> Value {
    let Some(list) = value.as_array() else {
        return value.clone();
    };
    let mut kept: Vec<Value> = list.iter().take(MAX_ACTIONS_EMITTED).map(text).collect();
    if list.len() > MAX_ACTIONS_EMITTED {
        kept.push(Value::from(format!(
            "…+{}",
            list.len() - MAX_ACTIONS_EMITTED
        )));
    }
    Value::Array(kept)
}

fn text(value: &Value) -> Value {
    match value.as_str() {
        Some(text) => cut(text, MAX_TEXT).into(),
        None => value.clone(),
    }
}

fn lines(node: &Value) -> impl Iterator<Item = &str> {
    node["text"]["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|line| line["text"].as_str())
}

fn changed_text(before: &Value, after: &Value) -> (Value, Value) {
    let (Some(old), Some(new)) = (before.as_str(), after.as_str()) else {
        return (text(before), text(after));
    };
    if old.chars().nth(MAX_TEXT).is_none() && new.chars().nth(MAX_TEXT).is_none() {
        return (old.into(), new.into());
    }
    let shared = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let skip = shared.saturating_sub(20);
    let side = |text: &str| {
        let tail: String = text.chars().skip(skip).collect();
        let start = if skip > 0 { "…" } else { "" };
        Value::from(format!("{start}{}", cut(&tail, MAX_TEXT)))
    };
    (side(old), side(new))
}

fn changed_lines(before: &Value, after: &Value) -> (Value, Value) {
    let (old, new): (Vec<_>, Vec<_>) = (lines(before).collect(), lines(after).collect());
    let same =
        |pairs: &mut dyn Iterator<Item = (&&str, &&str)>| pairs.take_while(|(a, b)| a == b).count();
    let start = same(&mut old.iter().zip(&new));
    let end = same(&mut old[start..].iter().rev().zip(new[start..].iter().rev()));
    let side = |lines: &[&str]| lines[start..lines.len() - end].join("\n");
    changed_text(&side(&old).into(), &side(&new).into())
}
