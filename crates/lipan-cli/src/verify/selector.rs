//! Find controls in a semantic snapshot with the selectors that action scripts use.
use serde_json::Value;

pub(crate) fn children(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}

/// The spelling action scripts use after `@`.
pub(crate) fn role(node: &Value) -> String {
    node["role"].as_str().unwrap_or("unknown").replace('_', "-")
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

pub(crate) fn is_selector(text: &str) -> bool {
    text == "focused" || text.starts_with(['#', '@']) || text.starts_with("text~")
}

/// Every match in display order, each as the chain of nodes from the root to it.
pub(crate) fn find<'a>(root: &'a Value, selector: &str) -> Vec<Vec<&'a Value>> {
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
pub(crate) fn focused(root: &Value) -> Option<&Value> {
    find(root, "focused").pop()?.pop()
}

/// IDs to try instead of one that is missing, likely typing errors first.
pub(crate) fn similar(root: &Value, selector: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        ids.extend(node["automation_id"].as_str().map(|id| format!("#{id}")));
        stack.extend(children(node));
    }
    let shared = |id: &str| {
        let same = |(a, b): &(char, char)| a == b;
        let start = id.chars().zip(selector.chars()).take_while(same).count();
        let end = id.chars().rev().zip(selector.chars().rev());
        start + end.take_while(same).count()
    };
    ids.sort_by(|a, b| shared(b).cmp(&shared(a)).then_with(|| a.cmp(b)));
    ids.dedup();
    ids.truncate(12);
    ids
}

/// The verb and argument of each action, both trimmed.
pub(crate) fn actions(script: &str) -> impl Iterator<Item = (&str, &str)> {
    script
        .split(';')
        .map(str::trim)
        .filter(|action| !action.is_empty())
        .map(|action| action.split_once(':').unwrap_or((action, "")))
        .map(|(verb, arg)| (verb.trim(), arg.trim()))
}

/// The predicate and selector of `wait-for`. The timeout comes last.
pub(crate) fn waits_for(arg: &str) -> Option<(&str, &str)> {
    let (predicate, rest) = arg.split_once(',')?;
    Some((predicate.trim(), rest.rsplit_once(',')?.0.trim()))
}
