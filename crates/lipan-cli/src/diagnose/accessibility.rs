//! Accessibility and semantic consistency audit over `tui-lipan.semantic/2`
//! JSON snapshots for `lipan diagnose --accessibility` and
//! `lipan verify --accessibility`.
//!
//! Finding codes and severities come directly from
//! [`tui_lipan::AccessibilityFindingCode`] so the CLI and in-process
//! [`tui_lipan::SemanticTree::audit_accessibility`] stay aligned. Reports never
//! include node names, values, descriptions, text lines, or numeric ranges.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use tui_lipan::{AccessibilityFindingCode, AccessibilitySeverity, Rect};

/// Run the full accessibility audit on a `tui-lipan.semantic/2` snapshot.
/// Errors come first, then warnings, in deterministic rule and tree order.
pub(crate) fn analyze(snapshot: &Value) -> Vec<Value> {
    if snapshot["schema"] != "tui-lipan.semantic/2" {
        let none = json!({"x": 0, "y": 0, "w": 0, "h": 0});
        return vec![json!({
            "code": "unsupported_snapshot",
            "severity": AccessibilitySeverity::Error.as_str(),
            "id": null,
            "role": "application",
            "message": "Expected a tui-lipan.semantic/2 snapshot, so nothing was checked.",
            "bounds": none,
            "clipped_bounds": none,
        })];
    }

    let tree = SnapshotTree::new(&snapshot["root"]);
    let mut findings = Vec::new();
    tree.duplicate_automation_ids(&mut findings);
    tree.focus_and_modals(&mut findings);
    tree.contract_invariants(&mut findings);
    tree.interactive_naming_and_roles(&mut findings);
    findings.sort_by_key(|f| f["severity"] != AccessibilitySeverity::Error.as_str());
    findings
}

/// Run the accessibility audit alongside `diagnose::rules::analyze`, omitting
/// findings already emitted by the layout/identity pass so the same defect is
/// not reported twice.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn analyze_for_diagnose(snapshot: &Value, existing: &[Value]) -> Vec<Value> {
    let has_focus_hidden = existing.iter().any(|f| f["code"] == "focus_hidden");
    let has_dup_id = existing
        .iter()
        .any(|f| f["code"] == "duplicate_automation_id");
    let has_modal_no_focus = existing.iter().any(|f| f["code"] == "modal_without_focus");

    analyze(snapshot)
        .into_iter()
        .filter(|finding| {
            let code = finding["code"].as_str().unwrap_or_default();
            if code == "unsupported_snapshot" && existing.iter().any(|f| f["code"] == code) {
                return false;
            }
            if code == AccessibilityFindingCode::DuplicateAutomationId.as_str() && has_dup_id {
                return false;
            }
            if code == AccessibilityFindingCode::ModalWithoutFocus.as_str() && has_modal_no_focus {
                return false;
            }
            if code == AccessibilityFindingCode::FocusedOutOfView.as_str() && has_focus_hidden {
                return false;
            }
            true
        })
        .collect()
}

struct Node<'a> {
    json: &'a Value,
    role: &'a str,
    id: Option<&'a str>,
    name: Option<&'a str>,
    description: Option<&'a str>,
    bounds: Rect,
    visible: Rect,
    overlay: Option<u64>,
    parent: Option<usize>,
    end: usize,
    composite_internal: bool,
    sensitive: bool,
}

impl Node<'_> {
    fn is(&self, key: &str) -> bool {
        self.json[key] == true
    }

    fn can(&self, action: &str) -> bool {
        self.json["actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|a| a == action))
    }

    fn has_any_action(&self) -> bool {
        self.json["actions"]
            .as_array()
            .is_some_and(|actions| !actions.is_empty())
    }

    fn has_primary_interactive_action(&self) -> bool {
        self.json["actions"].as_array().is_some_and(|actions| {
            actions.iter().any(|a| {
                matches!(
                    a.as_str(),
                    Some(
                        "click"
                            | "focus"
                            | "set_value"
                            | "toggle"
                            | "expand"
                            | "collapse"
                            | "increment"
                            | "decrement"
                            | "set_text_selection"
                    )
                )
            })
        })
    }

    fn has_mutating_action(&self) -> bool {
        self.json["actions"].as_array().is_some_and(|actions| {
            actions.iter().any(|a| {
                matches!(
                    a.as_str(),
                    Some("set_value" | "toggle" | "increment" | "decrement")
                )
            })
        })
    }

    fn has_children(&self) -> bool {
        self.json["children"]
            .as_array()
            .is_some_and(|children| !children.is_empty())
    }

    fn is_own_sensitive(&self) -> bool {
        self.json["value"]["sensitivity"].as_str() == Some("sensitive")
    }

    fn finding(&self, code: AccessibilityFindingCode, message: String) -> Value {
        json!({
            "code": code.as_str(),
            "severity": code.default_severity().as_str(),
            "id": self.id,
            "role": self.role,
            "message": message,
            "bounds": self.json["bounds"],
            "clipped_bounds": self.json["clipped_bounds"],
        })
    }

    fn related_ref(&self) -> Value {
        json!({
            "id": self.id,
            "role": self.role,
            "bounds": self.json["bounds"],
        })
    }
}

struct SnapshotTree<'a> {
    nodes: Vec<Node<'a>>,
    active_modal: Option<(u64, usize)>,
}

impl<'a> SnapshotTree<'a> {
    fn new(root: &'a Value) -> Self {
        let mut nodes = Vec::new();
        collect(root, None, false, false, &mut nodes);
        let active_modal = nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.is("modal") && node.is("in_view"))
            .filter_map(|(idx, node)| node.overlay.map(|order| (order, idx)))
            .max_by_key(|&(order, idx)| (order, idx));
        Self {
            nodes,
            active_modal,
        }
    }

    fn ancestors(&self, idx: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.nodes[idx].parent, |&cur| self.nodes[cur].parent)
    }

    fn has_focused_ancestor(&self, idx: usize) -> bool {
        self.ancestors(idx).any(|i| self.nodes[i].is("focused"))
    }

    fn has_terminal_ancestor(&self, idx: usize) -> bool {
        self.ancestors(idx)
            .any(|i| self.nodes[i].role == "terminal")
    }

    fn behind_active_modal(&self, node: &Node) -> bool {
        let Some((modal_order, _)) = self.active_modal else {
            return false;
        };
        node.overlay < Some(modal_order)
    }

    fn scrolled_out_of_viewport(&self, idx: usize) -> bool {
        let node = &self.nodes[idx];
        if node.bounds.is_empty() {
            return false;
        }
        for ancestor_idx in self.ancestors(idx) {
            let ancestor = &self.nodes[ancestor_idx];
            if ancestor.overlay != node.overlay || ancestor.parent.is_none() {
                break;
            }
            if ancestor.can("scroll") || ancestor.role == "generic" {
                return true;
            }
            if ancestor.bounds.intersection(&node.bounds) != node.bounds {
                return false;
            }
        }
        false
    }

    fn descendants(&self, idx: usize) -> impl Iterator<Item = &Node<'a>> {
        self.nodes[idx + 1..self.nodes[idx].end].iter()
    }

    fn duplicate_automation_ids(&self, findings: &mut Vec<Value>) {
        let mut by_id: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (idx, node) in self.nodes.iter().enumerate() {
            if let Some(id) = node.id {
                by_id.entry(id).or_default().push(idx);
            }
        }
        let mut duplicates: Vec<Vec<usize>> = by_id
            .into_values()
            .filter(|indices| indices.len() > 1)
            .collect();
        duplicates.sort_by_key(|indices| indices[0]);

        for indices in duplicates {
            let count = indices.len();
            let mut finding = self.nodes[indices[0]].finding(
                AccessibilityFindingCode::DuplicateAutomationId,
                format!(
                    "{count} realized nodes share this automation ID; assign each control a unique automation ID."
                ),
            );
            finding["count"] = count.into();
            findings.push(finding);
        }
    }

    fn focus_and_modals(&self, findings: &mut Vec<Value>) {
        let mut focus_roots = Vec::new();
        let mut focus_outside_modal = false;

        for (idx, node) in self.nodes.iter().enumerate() {
            if !node.is("focused") {
                continue;
            }

            if !node.is("enabled") {
                findings.push(node.finding(
                    AccessibilityFindingCode::FocusedDisabledNode,
                    "Node reports keyboard focus while disabled; move focus to an enabled control."
                        .into(),
                ));
            }

            if !self.has_focused_ancestor(idx) {
                focus_roots.push(idx);

                if node.is("enabled") && !node.can("focus") && !self.has_terminal_ancestor(idx) {
                    findings.push(node.finding(
                        AccessibilityFindingCode::FocusedUnfocusableNode,
                        "Node reports keyboard focus without advertising the Focus action.".into(),
                    ));
                }

                if !node.is("in_view") && !self.scrolled_out_of_viewport(idx) {
                    findings.push(node.finding(
                        AccessibilityFindingCode::FocusedOutOfView,
                        "Focused node has no visible cells outside a scrollable viewport; keep it visible or move focus."
                            .into(),
                    ));
                }

                if let Some((modal_order, modal_idx)) = self.active_modal
                    && node.overlay < Some(modal_order)
                {
                    focus_outside_modal = true;
                    let mut finding = node.finding(
                        AccessibilityFindingCode::FocusOutsideActiveModal,
                        "Keyboard focus is behind an open modal dialog; move focus inside the active modal."
                            .into(),
                    );
                    finding["related"] = self.nodes[modal_idx].related_ref();
                    findings.push(finding);
                }
            }
        }

        if focus_roots.len() > 1 {
            let count = focus_roots.len();
            let mut finding = self.nodes[focus_roots[0]].finding(
                AccessibilityFindingCode::MultipleFocusedNodes,
                format!(
                    "{count} independent nodes report keyboard focus simultaneously; only one focus target may be active."
                ),
            );
            finding["count"] = count.into();
            findings.push(finding);
        }

        if let Some((modal_order, modal_idx)) = self.active_modal
            && !focus_outside_modal
        {
            let in_modal_layer = |node: &&Node<'a>| node.overlay >= Some(modal_order);
            let has_focusable = self
                .nodes
                .iter()
                .filter(in_modal_layer)
                .any(|n| n.is("enabled") && n.can("focus"));
            let has_focused = self
                .nodes
                .iter()
                .filter(in_modal_layer)
                .any(|n| n.is("focused"));
            if has_focusable && !has_focused {
                findings.push(self.nodes[modal_idx].finding(
                    AccessibilityFindingCode::ModalWithoutFocus,
                    "Open modal dialog contains focusable controls, but none holds focus; request focus inside the modal."
                        .into(),
                ));
            }
        }
    }

    fn contract_invariants(&self, findings: &mut Vec<Value>) {
        for (idx, node) in self.nodes.iter().enumerate() {
            if let Some(reason) = actionable_mismatch_reason(node) {
                findings
                    .push(node.finding(AccessibilityFindingCode::ActionableStateMismatch, reason));
            }

            if idx == 0 {
                continue;
            }

            if node.is("enabled") && node.is("read_only") && node.has_mutating_action() {
                findings.push(node.finding(
                    AccessibilityFindingCode::ReadOnlyWithEditableAction,
                    "Read-only node advertises a value-mutating action; omit SetValue, Toggle, Increment, and Decrement when read-only."
                        .into(),
                ));
            }

            if let Some(reason) = expand_collapse_mismatch_reason(node) {
                findings
                    .push(node.finding(AccessibilityFindingCode::ExpandCollapseMismatch, reason));
            }

            if let Some(reason) = invalid_range_reason(&node.json["range"]) {
                findings.push(node.finding(AccessibilityFindingCode::InvalidRange, reason));
            }
        }
    }

    fn interactive_naming_and_roles(&self, findings: &mut Vec<Value>) {
        for (idx, node) in self.nodes.iter().enumerate() {
            if idx == 0 || self.behind_active_modal(node) {
                continue;
            }

            if (node.role == "dialog" || node.is("modal"))
                && node.is("in_view")
                && !has_non_blank(node.name)
                && !self
                    .descendants(idx)
                    .any(|child| child.role == "heading" && has_non_blank(child.name))
            {
                findings.push(node.finding(
                    AccessibilityFindingCode::UnnamedDialog,
                    "Visible dialog has no accessible name; set a dialog title or .semantic_name(...)."
                        .into(),
                ));
            }

            if node.is("enabled")
                && node.is("invalid")
                && !node.sensitive
                && !self.descendants(idx).any(Node::is_own_sensitive)
                && !has_non_blank(node.description)
                && !self.descendants(idx).any(|child| {
                    !child.sensitive
                        && matches!(child.json["live"].as_str(), Some("polite" | "assertive"))
                        && has_non_blank(child.name)
                })
            {
                findings.push(node.finding(
                    AccessibilityFindingCode::InvalidControlWithoutDescription,
                    "Invalid control has no error description; provide a description or live error message explaining what to fix."
                        .into(),
                ));
            }

            if !node.is("enabled") || node.composite_internal {
                continue;
            }

            if requires_accessible_name(node) && !self.has_effective_accessible_name(idx, node) {
                findings.push(node.finding(
                    AccessibilityFindingCode::UnnamedInteractiveControl,
                    "Enabled interactive control has no accessible name; add a label, placeholder, Field wrapper, or .semantic_name(...)."
                        .into(),
                ));
            }

            if node.role == "generic"
                && !node.has_children()
                && node.has_primary_interactive_action()
            {
                findings.push(node.finding(
                    AccessibilityFindingCode::InteractiveGenericRole,
                    "Interactive leaf uses SemanticRole::Generic; assign an explicit control role with .semantic_role(...)."
                        .into(),
                ));
            }
        }
    }

    fn has_effective_accessible_name(&self, idx: usize, node: &Node) -> bool {
        if has_non_blank(node.name) {
            return true;
        }
        if matches!(node.role, "list_item" | "tree_item") {
            return self
                .descendants(idx)
                .any(|child| !child.sensitive && has_non_blank(child.name));
        }
        false
    }
}

fn collect<'a>(
    json: &'a Value,
    parent: Option<usize>,
    composite_internal: bool,
    ancestor_sensitive: bool,
    nodes: &mut Vec<Node<'a>>,
) {
    let (Some(role), Some(bounds), Some(visible)) = (
        json["role"].as_str(),
        rect(&json["bounds"]),
        rect(&json["clipped_bounds"]),
    ) else {
        return;
    };
    let idx = nodes.len();
    let sensitive =
        ancestor_sensitive || json["value"]["sensitivity"].as_str() == Some("sensitive");
    let child_internal = composite_internal
        || matches!(
            role,
            "button"
                | "link"
                | "checkbox"
                | "radio"
                | "combo_box"
                | "slider"
                | "spin_button"
                | "text_box"
                | "text_area"
                | "hex_area"
                | "tab"
                | "menu_item"
        )
        || (role == "group" && !json["value"].is_null());

    nodes.push(Node {
        json,
        role,
        id: json["automation_id"].as_str(),
        name: json["name"].as_str(),
        description: json["description"].as_str(),
        bounds,
        visible,
        overlay: json["overlay_order"].as_u64(),
        parent,
        end: idx + 1,
        composite_internal,
        sensitive,
    });

    for child in json["children"].as_array().into_iter().flatten() {
        collect(child, Some(idx), child_internal, sensitive, nodes);
    }
    nodes[idx].end = nodes.len();
}

fn has_non_blank(text: Option<&str>) -> bool {
    text.is_some_and(|s| !s.trim().is_empty())
}

fn requires_accessible_name(node: &Node) -> bool {
    if !node.has_primary_interactive_action() {
        return false;
    }
    match node.role {
        "button" | "text_box" | "text_area" | "hex_area" | "checkbox" | "radio" | "combo_box"
        | "slider" | "spin_button" | "link" | "tab" | "menu_item" | "list_item" | "tree_item"
        | "progress_bar" | "separator" | "image" => true,
        "generic" | "group" => !node.has_children(),
        _ => false,
    }
}

fn actionable_mismatch_reason(node: &Node) -> Option<String> {
    let expected_in_view = node.visible.w > 0 && node.visible.h > 0;
    if node.json["in_view"].as_bool() != Some(expected_in_view) {
        return Some(
            "Node in_view flag disagrees with whether clipped_bounds has positive area.".into(),
        );
    }
    let enabled = node.is("enabled");
    let covered = node.is("covered");
    let has_actions = node.has_any_action();
    if covered && (!enabled || !expected_in_view || !has_actions) {
        return Some(
            "Node reports covered=true while disabled, out of view, or listing no actions.".into(),
        );
    }
    if let Some(actionable) = node.json["actionable"].as_bool() {
        let expected = enabled && expected_in_view && !covered && has_actions;
        if actionable != expected {
            return Some(
                "Node actionable flag disagrees with (enabled && in_view && !covered && !actions.is_empty())."
                    .into(),
            );
        }
    }
    None
}

fn expand_collapse_mismatch_reason(node: &Node) -> Option<String> {
    let has_expand = node.can("expand");
    let has_collapse = node.can("collapse");
    if has_expand && has_collapse {
        return Some("Node advertises both Expand and Collapse actions simultaneously.".into());
    }
    match (node.json["expanded"].as_bool(), has_expand, has_collapse) {
        (Some(true), true, false) => {
            Some("Expanded node advertises Expand instead of Collapse.".into())
        }
        (Some(false), false, true) => {
            Some("Collapsed node advertises Collapse instead of Expand.".into())
        }
        (None, true, _) | (None, _, true) => {
            Some("Node advertises Expand or Collapse without reporting an expanded state.".into())
        }
        _ => None,
    }
}

fn invalid_range_reason(range: &Value) -> Option<String> {
    let obj = range.as_object()?;
    let value = obj.get("value").and_then(Value::as_f64);
    let min = obj.get("min").and_then(Value::as_f64);
    let max = obj.get("max").and_then(Value::as_f64);
    let step = obj.get("step").and_then(Value::as_f64);

    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        return Some("SemanticRange min exceeds max.".into());
    }
    if let Some(step) = step
        && step <= 0.0
    {
        return Some("SemanticRange step must be positive.".into());
    }
    if let Some(value) = value {
        if let Some(min) = min
            && value < min
        {
            return Some("SemanticRange value is below min.".into());
        }
        if let Some(max) = max
            && value > max
        {
            return Some("SemanticRange value exceeds max.".into());
        }
    }
    None
}

fn rect(value: &Value) -> Option<Rect> {
    Some(Rect {
        x: value["x"].as_i64()?.try_into().ok()?,
        y: value["y"].as_i64()?.try_into().ok()?,
        w: value["w"].as_u64()?.try_into().ok()?,
        h: value["h"].as_u64()?.try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type Cells = (i64, i64, u64, u64);

    fn rect_json((x, y, w, h): Cells) -> Value {
        json!({"x": x, "y": y, "w": w, "h": h})
    }

    fn node(role: &str, name: Option<&str>, bounds: Cells) -> Value {
        let in_view = bounds.2 > 0 && bounds.3 > 0;
        let actions = match role {
            "button" | "text_box" | "checkbox" | "combo_box" => json!(["click", "focus"]),
            "scroll_view" => json!(["scroll"]),
            _ => json!([]),
        };
        let actionable = in_view && !actions.as_array().unwrap().is_empty();
        json!({
            "automation_id": null,
            "role": role,
            "name": name,
            "description": null,
            "value": null,
            "range": null,
            "text": null,
            "live": "off",
            "focused": false,
            "enabled": true,
            "read_only": false,
            "invalid": false,
            "busy": false,
            "modal": false,
            "selected": null,
            "expanded": null,
            "checked": null,
            "level": null,
            "bounds": rect_json(bounds),
            "clipped_bounds": rect_json(bounds),
            "in_view": in_view,
            "covered": false,
            "actionable": actionable,
            "actions": actions,
            "overlay_order": null,
            "truncated": [],
            "children": [],
        })
    }

    fn snapshot(children: Vec<Value>) -> Value {
        let mut root = node("application", None, (0, 0, 80, 24));
        root["children"] = json!(children);
        json!({
            "schema": "tui-lipan.semantic/2",
            "generation": 1,
            "viewport": rect_json((0, 0, 80, 24)),
            "root": root,
        })
    }

    #[test]
    fn clean_accessible_snapshot_passes() {
        let mut btn = node("button", Some("Save"), (0, 0, 10, 1));
        btn["automation_id"] = json!("save");
        btn["focused"] = json!(true);
        let scroll = node("scroll_view", None, (0, 2, 80, 20));
        assert!(analyze(&snapshot(vec![btn, scroll])).is_empty());
    }

    #[test]
    fn reports_unnamed_controls_focus_and_action_mismatches_without_leaking_secrets() {
        let mut unnamed = node("button", Some("   "), (0, 0, 10, 1));
        unnamed["automation_id"] = json!("blank_btn");

        let mut secret_ro = node("text_box", Some("hunter2-name"), (0, 2, 20, 1));
        secret_ro["automation_id"] = json!("secret");
        secret_ro["read_only"] = json!(true);
        secret_ro["invalid"] = json!(true);
        secret_ro["description"] = json!("hunter2-err");
        secret_ro["value"] = json!({"text": null, "sensitivity": "sensitive"});
        secret_ro["actions"] = json!(["focus", "set_value"]);

        let mut bad_expand = node("button", Some("More"), (0, 4, 10, 1));
        bad_expand["expanded"] = json!(true);
        bad_expand["actions"] = json!(["click", "focus", "expand"]);

        let findings = analyze(&snapshot(vec![unnamed, secret_ro, bad_expand]));
        let codes: Vec<_> = findings.iter().filter_map(|f| f["code"].as_str()).collect();
        assert!(
            codes.contains(&"unnamed_interactive_control"),
            "{findings:?}"
        );
        assert!(
            codes.contains(&"read_only_with_editable_action"),
            "{findings:?}"
        );
        assert!(codes.contains(&"expand_collapse_mismatch"), "{findings:?}");
        assert!(
            !codes.contains(&"invalid_control_without_description"),
            "sensitive controls must not warn when description is suppressed: {findings:?}"
        );

        let serialized = json!(findings).to_string();
        assert!(
            !serialized.contains("hunter2"),
            "leaked secret: {serialized}"
        );
    }

    #[test]
    fn diagnose_merge_deduplicates_overlapping_rules() {
        let mut a = node("button", Some("A"), (0, 0, 10, 1));
        a["automation_id"] = json!("dup");
        let mut b = node("button", None, (0, 2, 10, 1));
        b["automation_id"] = json!("dup");
        let snap = snapshot(vec![a, b]);

        let base = super::super::rules::analyze(&snap);
        let extra = analyze_for_diagnose(&snap, &base);

        // duplicate_automation_id is already in base, so extra only adds unnamed_interactive_control.
        assert!(base.iter().any(|f| f["code"] == "duplicate_automation_id"));
        assert!(!extra.iter().any(|f| f["code"] == "duplicate_automation_id"));
        assert!(
            extra
                .iter()
                .any(|f| f["code"] == "unnamed_interactive_control")
        );
    }

    #[test]
    fn focused_terminal_descendant_without_focus_action_is_exempt() {
        let mut child = node("text_box", Some("Search"), (2, 2, 20, 1));
        child["focused"] = json!(true);
        child["read_only"] = json!(true);
        child["actions"] = json!([]);
        child["actionable"] = json!(false);

        let mut terminal = node("terminal", None, (0, 0, 80, 24));
        terminal["actions"] = json!(["click", "focus", "scroll"]);
        terminal["actionable"] = json!(true);
        terminal["children"] = json!([child.clone()]);

        assert!(analyze(&snapshot(vec![terminal])).is_empty());

        let mut group = node("group", None, (0, 0, 80, 24));
        group["children"] = json!([child]);
        let findings = analyze(&snapshot(vec![group]));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0]["code"], "focused_unfocusable_node");
    }
}
