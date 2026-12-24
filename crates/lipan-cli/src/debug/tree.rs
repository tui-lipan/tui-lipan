//! Find and compare controls in semantic snapshots. The app redacts private
//! values before they reach this process.
use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Map, Value, json};

/// Enough to follow one step without keeping whole documents in the history.
const MAX_CHANGES: usize = 200;
const MAX_TEXT: usize = 512;

pub(super) fn children(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}

/// The spelling action scripts use after `@`.
pub(super) fn role(node: &Value) -> String {
    node["role"].as_str().unwrap_or("unknown").replace('_', "-")
}

fn named(node: &Value) -> Option<&str> {
    node["name"].as_str().filter(|name| !name.is_empty())
}

/// A node without its children and the lines of its text.
pub(super) fn brief(node: &Value) -> Value {
    let kept = node.as_object().into_iter().flatten();
    kept.filter(|(key, _)| !matches!(key.as_str(), "children" | "text"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Map<_, _>>()
        .into()
}

fn matches(node: &Value, selector: &str) -> bool {
    if let Some(id) = selector.strip_prefix('#') {
        node["automation_id"] == id
    } else if let Some(wanted) = selector.strip_prefix('@') {
        match wanted.split_once('=') {
            Some((wanted, name)) => role(node) == wanted && node["name"] == name,
            None => role(node) == wanted,
        }
    } else if let Some(needle) = selector.strip_prefix("text~") {
        // The same text as SemanticNode::searchable_text.
        let parts = [&node["name"], &node["value"]["text"]];
        let parts: Vec<_> = parts.into_iter().filter_map(Value::as_str).collect();
        parts.join(" ").contains(needle)
    } else {
        selector == "focused" && node["focused"] == true
    }
}

pub(super) fn is_selector(text: &str) -> bool {
    text == "focused" || text.starts_with(['#', '@']) || text.starts_with("text~")
}

/// Every match in display order, each as the chain of nodes from the root to it.
pub(super) fn find<'a>(root: &'a Value, selector: &str) -> Vec<Vec<&'a Value>> {
    fn walk<'a>(
        node: &'a Value,
        selector: &str,
        chain: &mut Vec<&'a Value>,
        found: &mut Vec<Vec<&'a Value>>,
    ) {
        chain.push(node);
        if matches(node, selector) {
            found.push(chain.clone());
        }
        for child in children(node) {
            walk(child, selector, chain, found);
        }
        chain.pop();
    }
    let mut found = Vec::new();
    walk(root, selector, &mut Vec::new(), &mut found);
    found
}

/// The innermost focused node. A combo box and its text box can both have focus.
pub(super) fn focused(root: &Value) -> Option<&Value> {
    find(root, "focused").pop()?.pop()
}

/// IDs to try instead of one that is missing, likely typing errors first.
pub(super) fn similar(root: &Value, selector: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        ids.extend(node["automation_id"].as_str().map(|id| format!("#{id}")));
        stack.extend(children(node));
    }
    let shared = |id: &str| {
        id.chars()
            .zip(selector.chars())
            .take_while(|(a, b)| a == b)
            .count()
    };
    ids.sort_by(|a, b| shared(b).cmp(&shared(a)).then_with(|| a.cmp(b)));
    ids.dedup();
    ids.truncate(12);
    ids
}

/// The widgets a script points at. Typed text is never a target.
pub(super) fn targets(script: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (verb, arg) in actions(script) {
        if types(verb) {
            continue;
        }
        let ends: Vec<_> = match verb {
            "drag" => arg.split('>').collect(),
            "wait-for" => waits_for(arg)
                .map(|(_, selector)| selector)
                .into_iter()
                .collect(),
            "scroll" => vec![arg.rsplit_once(',').map_or(arg, |(target, _)| target)],
            _ => vec![arg],
        };
        for target in ends.into_iter().map(str::trim) {
            if is_selector(target) && target != "focused" && !found.contains(&target) {
                found.push(target);
            }
        }
    }
    found
}

fn actions(script: &str) -> impl Iterator<Item = (&str, &str)> {
    script
        .split(';')
        .map(str::trim)
        .filter(|action| !action.is_empty())
        .map(|action| action.split_once(':').unwrap_or((action, "")))
        .map(|(verb, arg)| (verb.trim(), arg.trim()))
}

fn types(verb: &str) -> bool {
    matches!(verb, "type" | "key" | "repeat")
}

/// The predicate and selector of `wait-for`. The timeout comes last.
fn waits_for(arg: &str) -> Option<(&str, &str)> {
    let (predicate, rest) = arg.split_once(',')?;
    Some((predicate.trim(), rest.rsplit_once(',')?.0.trim()))
}

fn compares_text(predicate: &str) -> bool {
    predicate.starts_with("value=") || predicate.starts_with("text=")
}

/// Whether an action types something readable. Unknown key names count.
fn is_literal(verb: &str, arg: &str) -> bool {
    const NAMED: [&str; 16] = [
        "tab",
        "backtab",
        "enter",
        "return",
        "esc",
        "escape",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "pageup",
        "pagedown",
        "backspace",
        "delete",
    ];
    if verb == "type" {
        return true;
    }
    let key = arg.to_lowercase();
    let shortcut = ["ctrl+", "alt+"].iter().any(|held| key.contains(held));
    let key = key.strip_prefix("shift+").unwrap_or(&key);
    types(verb) && !shortcut && !NAMED.contains(&key)
}

/// Terminals count, as they do for native recordings, because a password
/// prompt there looks like any other.
fn private(node: &Value) -> bool {
    node["role"] == "terminal"
        || (!node["value"].is_null() && node["value"]["sensitivity"] != "public")
}

/// Whether a match, or a container around it, is private.
fn any_private(root: &Value, selector: &str) -> bool {
    find(root, selector).into_iter().flatten().any(private)
}

/// Whether text is compared with a private control, or with one that neither
/// snapshot shows. It may have been a password prompt in between.
fn compares_privately(selector: &str, before: &Value, after: &Value) -> bool {
    let roots = [before, after];
    roots.iter().any(|root| any_private(root, selector))
        || roots.iter().all(|root| find(root, selector).is_empty())
}

pub(super) fn expects_privately(expect: &Value, before: &Value, after: &Value) -> bool {
    let id = expect["id"].as_str().unwrap_or_default();
    (expect.get("value").is_some() || expect.get("text_contains").is_some())
        && compares_privately(&format!("#{id}"), before, after)
}

/// Whether a script may hold private text. Nobody sees the screen between its
/// actions, so text counts as public only while a visible public control
/// certainly has focus. A prompt can open and close within one script.
pub(super) fn acts_privately(script: &str, before: &Value, after: &Value) -> bool {
    let mut certain = !any_private(before, "focused");
    let mut focused = focused(before).is_some();
    let mut typed = false;
    for (verb, arg) in actions(script) {
        if is_literal(verb, arg) {
            typed = true;
            // Text can move focus with a control character. Without a visible
            // focus it can land in a control hidden from the tree.
            if !certain || arg.contains(char::is_control) || (verb == "type" && !focused) {
                return true;
            }
        } else if verb == "focus" {
            let selector = match is_selector(arg) {
                true => arg.to_owned(),
                false => format!("#{arg}"),
            };
            certain = find(before, &selector).len() == 1 && !any_private(before, &selector);
            focused = certain;
        } else if verb == "wait-for" {
            if waits_for(arg).is_some_and(|(predicate, selector)| {
                compares_text(predicate) && compares_privately(selector, before, after)
            }) {
                return true;
            }
            certain = false;
        } else {
            certain = false;
        }
    }
    typed && any_private(after, "focused")
}

/// A step that has not run yet, without its text. Where that text will go is
/// still unknown.
pub(super) fn outline(mut step: Value) -> Value {
    const HIDDEN: &str = "(hidden)";
    if let Some(script) = step["act"].as_str() {
        let parts: Vec<_> = actions(script)
            .map(|(verb, arg)| match waits_for(arg) {
                _ if is_literal(verb, arg) => format!("{verb}:{HIDDEN}"),
                Some((predicate, _)) if verb == "wait-for" && compares_text(predicate) => {
                    let (name, _) = predicate.split_once('=').unwrap_or((predicate, ""));
                    let (_, rest) = arg.split_once(',').unwrap_or((arg, ""));
                    format!("{verb}:{name}={HIDDEN},{rest}")
                }
                _ if arg.is_empty() => verb.to_owned(),
                _ => format!("{verb}:{arg}"),
            })
            .collect();
        step["act"] = parts.join("; ").into();
    }
    for key in ["value", "text_contains"] {
        if let Some(text) = step["expect"].get_mut(key) {
            *text = HIDDEN.into();
        }
    }
    step
}

fn lines(node: &Value) -> impl Iterator<Item = &str> {
    let lines = node["text"]["lines"].as_array().into_iter().flatten();
    lines.filter_map(|line| line["text"].as_str())
}

/// Shorten long text, marking the cut.
pub(super) fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

pub(super) struct Changes {
    pub list: Vec<Value>,
    /// Changes left out of the list.
    pub omitted: usize,
    /// Controls without an automation ID that only changed place or size.
    pub moved: usize,
}

/// Compare two snapshots. Controls pair up under the same parent, by ID or by
/// name first and then by role, so a renamed control reads as one change. The
/// rest pair up anywhere, because a modal often wraps the whole screen.
pub(super) fn compare(before: &Value, after: &Value) -> Changes {
    let mut changes = Changes {
        list: Vec::new(),
        omitted: 0,
        moved: 0,
    };
    if before["viewport"] != after["viewport"] {
        changes.push(json!({
            "change": "resized",
            "before": before["viewport"],
            "after": after["viewport"],
        }));
    }
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    changes.nodes(&before["root"], &after["root"], &mut removed, &mut added);

    let key = |node| {
        let node: &Value = node;
        let id = node["automation_id"].as_str();
        let name = if id.is_none() { named(node) } else { None };
        (node["role"].as_str(), id, name)
    };
    let mut free: HashMap<_, VecDeque<usize>> = HashMap::new();
    for (index, node) in added.iter().enumerate() {
        free.entry(key(node)).or_default().push_back(index);
    }
    let mut kept = vec![false; added.len()];
    for node in removed {
        match free.get_mut(&key(node)).and_then(VecDeque::pop_front) {
            Some(index) => {
                kept[index] = true;
                changes.fields(node, added[index]);
            }
            None => changes.whole("removed", node),
        }
    }
    for (node, kept) in added.into_iter().zip(kept) {
        if !kept {
            changes.whole("added", node);
        }
    }
    changes
}

impl Changes {
    fn push(&mut self, change: Value) {
        if self.list.len() < MAX_CHANGES {
            self.list.push(change);
        } else {
            self.omitted += 1;
        }
    }

    fn nodes<'t>(
        &mut self,
        before: &'t Value,
        after: &'t Value,
        removed: &mut Vec<&'t Value>,
        added: &mut Vec<&'t Value>,
    ) {
        self.fields(before, after);
        let (before, after) = (children(before), children(after));
        let partners = pair(before, after);
        for (node, partner) in before.iter().zip(&partners) {
            match partner {
                Some(index) => self.nodes(node, &after[*index], removed, added),
                None => flatten(node, removed),
            }
        }
        let paired: HashSet<_> = partners.into_iter().flatten().collect();
        for (index, node) in after.iter().enumerate() {
            if !paired.contains(&index) {
                flatten(node, added);
            }
        }
    }

    fn fields(&mut self, before: &Value, after: &Value) {
        let fields = fields(before, after);
        if fields.is_empty() {
            return;
        }
        let geometry = fields
            .keys()
            .all(|key| matches!(key.as_str(), "bounds" | "in_view"));
        if geometry && after["automation_id"].is_null() {
            self.moved += 1;
            return;
        }
        self.push(json!({
            "change": "changed",
            "id": after["automation_id"],
            "role": after["role"],
            "name": text(&after["name"]),
            "fields": fields,
        }));
    }

    fn whole(&mut self, change: &str, node: &Value) {
        self.push(json!({
            "change": change,
            "id": node["automation_id"],
            "role": node["role"],
            "name": text(&node["name"]),
            "value": text(&node["value"]["text"]),
        }));
    }
}

/// Layout containers say nothing on their own. Their content does.
fn flatten<'t>(node: &'t Value, list: &mut Vec<&'t Value>) {
    if !node["automation_id"].is_null() || named(node).is_some() || !node["value"].is_null() {
        list.push(node);
    }
    for child in children(node) {
        flatten(child, list);
    }
}

fn text(value: &Value) -> Value {
    match value.as_str() {
        Some(text) => cut(text, MAX_TEXT).into(),
        None => value.clone(),
    }
}

/// For each node of `before`, the index of its partner in `after`.
fn pair(before: &[Value], after: &[Value]) -> Vec<Option<usize>> {
    fn label(node: &Value) -> Option<&str> {
        named(node).or_else(|| children(node).iter().find_map(label))
    }
    let mut partners = vec![None; before.len()];
    let mut taken = vec![false; after.len()];
    for by_label in [true, false] {
        let key = |node| {
            let node: &Value = node;
            let role = node["role"].as_str();
            // A container with another name is another container.
            let container = matches!(role, Some("group" | "generic"));
            let own = container.then(|| named(node));
            let label = by_label.then(|| label(node));
            (role, node["automation_id"].as_str(), own, label)
        };
        let mut free: HashMap<_, VecDeque<usize>> = HashMap::new();
        for (index, node) in after.iter().enumerate().filter(|(i, _)| !taken[*i]) {
            free.entry(key(node)).or_default().push_back(index);
        }
        for (node, partner) in before.iter().zip(&mut partners) {
            if partner.is_none()
                && let Some(index) = free.get_mut(&key(node)).and_then(VecDeque::pop_front)
            {
                *partner = Some(index);
                taken[index] = true;
            }
        }
    }
    partners
}

fn fields(before: &Value, after: &Value) -> Map<String, Value> {
    const STATES: [&str; 13] = [
        "name",
        "description",
        "focused",
        "enabled",
        "read_only",
        "invalid",
        "busy",
        "modal",
        "selected",
        "expanded",
        "checked",
        "in_view",
        "bounds",
    ];
    let mut fields = Map::new();
    let mut add = |key: &str, before: Value, after: Value| {
        if before != after {
            fields.insert(key.into(), json!({"before": before, "after": after}));
        }
    };
    for key in STATES {
        // Compare before cutting. Long texts can differ near the end only.
        if before[key] != after[key] {
            let (before, after) = changed_text(&before[key], &after[key]);
            add(key, before, after);
        }
    }
    let values = (&before["value"]["text"], &after["value"]["text"]);
    if values.0 != values.1 {
        let (before, after) = changed_text(values.0, values.1);
        add("value", before, after);
    } else if before["text"]["lines"] != after["text"]["lines"] {
        let (before, after) = changed_lines(before, after);
        add("text", before, after);
    }
    add(
        "number",
        before["range"]["value"].clone(),
        after["range"]["value"].clone(),
    );
    add(
        "caret",
        before["text"]["caret"].clone(),
        after["text"]["caret"].clone(),
    );
    fields
}

/// Both sides of a change that fit in the history. Drop a shared beginning only
/// when the difference would otherwise be cut off.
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

/// The run of visible lines that differ.
fn changed_lines(before: &Value, after: &Value) -> (Value, Value) {
    let (old, new): (Vec<_>, Vec<_>) = (lines(before).collect(), lines(after).collect());
    let same =
        |pairs: &mut dyn Iterator<Item = (&&str, &&str)>| pairs.take_while(|(a, b)| a == b).count();
    let start = same(&mut old.iter().zip(&new));
    let end = same(&mut old[start..].iter().rev().zip(new[start..].iter().rev()));
    let side = |lines: &[&str]| lines[start..lines.len() - end].join("\n");
    changed_text(&side(&old).into(), &side(&new).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, id: Option<&str>, name: Option<&str>, children: Vec<Value>) -> Value {
        json!({"role": role, "automation_id": id, "name": name, "value": null,
               "focused": false, "bounds": {"x":0,"y":0,"w":9,"h":1}, "children": children})
    }

    fn screen(children: Vec<Value>) -> Value {
        json!({"viewport": {"w":80,"h":24}, "root": node("application", None, None, children)})
    }

    #[test]
    fn a_removed_row_and_a_renamed_label_are_two_changes() {
        let row = |name| {
            node(
                "group",
                None,
                None,
                vec![node("button", None, Some(name), vec![])],
            )
        };
        let before = screen(vec![
            row("tea"),
            row("milk"),
            row("bread"),
            node("text", None, Some("3 left"), vec![]),
        ]);
        let mut after = screen(vec![
            row("milk"),
            row("bread"),
            node("text", None, Some("2 left"), vec![]),
        ]);
        after["root"]["children"][0]["bounds"]["y"] = json!(7);
        let changes = compare(&before, &after);
        let summary: Vec<_> = changes
            .list
            .iter()
            .map(|c| (c["change"].as_str().unwrap(), c["name"].as_str().unwrap()))
            .collect();
        assert_eq!(summary, [("changed", "2 left"), ("removed", "tea")]);
        assert_eq!(changes.list[0]["fields"]["name"]["before"], "3 left");
        assert_eq!(changes.moved, 1);
    }

    #[test]
    fn a_modal_that_wraps_the_screen_only_adds_itself() {
        let panel = |focused: bool| {
            let mut search = node("text_box", Some("search"), None, vec![]);
            search["focused"] = json!(focused);
            let open = node("button", None, Some("Open"), vec![]);
            node("group", None, Some("Files"), vec![search, open])
        };
        let row = |focused| node("group", None, None, vec![panel(focused)]);
        let dialog = node("dialog", None, Some("Delete?"), vec![]);
        let before = screen(vec![row(true)]);
        let after = screen(vec![node("group", None, None, vec![row(false), dialog])]);
        let changes = compare(&before, &after).list;
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert_eq!(changes[0]["id"], "search");
        assert_eq!(changes[0]["fields"]["focused"]["after"], false);
        assert_eq!(changes[1]["change"], "added");
        assert_eq!(changes[1]["name"], "Delete?");
        assert!(compare(&after, &after).list.is_empty());
    }

    #[test]
    fn a_change_at_the_end_of_a_long_value_stays_visible() {
        let mut before = screen(vec![node("text_box", Some("note"), None, vec![])]);
        let mut after = before.clone();
        let long = "é".repeat(2000);
        before["root"]["children"][0]["value"] = json!({"text": format!("{long}old")});
        after["root"]["children"][0]["value"] = json!({"text": format!("{long}new")});
        let value = &compare(&before, &after).list[0]["fields"]["value"];
        assert!(value["before"].as_str().unwrap().ends_with("éold"));
        assert!(value["after"].as_str().unwrap().ends_with("énew"));
    }

    #[test]
    fn text_is_private_unless_focus_is_certainly_public() {
        let screen = |focus: &str| {
            let mut user = node("text_box", Some("user"), None, vec![]);
            let mut password = node("text_box", Some("password"), None, vec![]);
            user["value"] = json!({"text": "", "sensitivity": "public"});
            password["value"] = json!({"text": null, "sensitivity": "masked"});
            for field in [&mut user, &mut password] {
                field["focused"] = json!(field["automation_id"] == focus);
            }
            node("group", None, None, vec![user, password])
        };
        let (user, password) = (screen("user"), screen("password"));
        for (script, before, private) in [
            ("type:ada", &user, false),
            ("focus:#user; type:ada; key:Enter", &password, false),
            ("focus:#user; key:Tab", &user, false),
            ("key:Enter", &password, false),
            ("type:secret", &password, true),
            ("key:s", &password, true),
            ("key:semicolon", &password, true),
            ("focus:#password; type:secret; focus:#user", &user, true),
            ("type:ada\tsecret", &user, true),
            ("wait-for:value=secret,#password,100", &user, true),
            ("wait-for:text=secret,#password,100", &user, true),
            ("wait-for:value=ada,#user,100", &user, false),
            // A prompt that opens and closes again leaves no trace on screen.
            ("click:#login; type:secret; key:Enter", &user, true),
            ("focus:#prompt; type:secret; key:Enter", &user, true),
            ("wait-for:value=secret,#prompt,100", &user, true),
        ] {
            assert_eq!(acts_privately(script, before, &user), private, "{script}");
        }
        assert!(acts_privately("type:pin1234", &user, &password));
        // Everything inside a sensitive container is private too.
        let mut vault = screen("user");
        vault["value"] = json!({"text": null, "sensitivity": "sensitive"});
        assert!(acts_privately("type:x", &vault, &vault));
        let expect = |id| json!({"id": id, "value": "secret"});
        assert!(expects_privately(&expect("password"), &user, &user));
        assert!(expects_privately(&expect("prompt"), &user, &user));
        assert!(!expects_privately(&expect("user"), &user, &user));
    }

    #[test]
    fn steps_that_have_not_run_hide_their_text() {
        let act = "focus:#password; type:secret; key:s; key:Tab; wait-for:value=secret,#a,9; drain";
        assert_eq!(
            outline(json!({"act": act}))["act"],
            "focus:#password; type:(hidden); key:(hidden); key:Tab; wait-for:value=(hidden),#a,9; drain"
        );
        let expect = outline(json!({"expect": {"id": "password", "value": "secret"}}));
        assert_eq!(
            expect["expect"],
            json!({"id": "password", "value": "(hidden)"})
        );
    }

    #[test]
    fn text_selectors_join_name_and_value_like_the_framework() {
        let mut save = node("button", None, Some("Save"), vec![]);
        save["value"] = json!({"text": "draft"});
        save["text"] = json!({"lines": [{"text": "only a line"}]});
        assert_eq!(find(&save, "text~Save draft").len(), 1);
        assert!(find(&save, "text~only a line").is_empty());
    }

    #[test]
    fn script_targets_skip_typed_text() {
        let script = "type:#not-a-target; click:#add; scroll:#list,down; \
                      drag:#card>@list=Done, today; wait-for:text=a,text~b, c,500; click:cell:1,2";
        assert_eq!(
            targets(script),
            ["#add", "#list", "#card", "@list=Done, today", "text~b, c"]
        );
    }
}
