//! Layout, focus and identity problems visible in one semantic snapshot.
//!
//! Rules report geometry and state, never a guess at the cause. When a widget
//! runs out of room the layout usually shrinks it, so `bounds` and
//! `clipped_bounds` agree and only the size gives the problem away.
//! See `docs/diagnostic-rules.md` for what each rule leaves out and why.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use serde_json::{Value, json};
use tui_lipan::Rect;

#[cfg(test)]
mod tests;

/// Roles a user operates. Containers such as groups pass a child's actions on.
const CONTROLS: &[&str] = &[
    "button",
    "checkbox",
    "combo_box",
    "hex_area",
    "image",
    "link",
    "list",
    "menu",
    "progress_bar",
    "radio",
    "scroll_view",
    "slider",
    "spin_button",
    "tab_list",
    "table",
    "terminal",
    "text_area",
    "text_box",
    "tree",
];

/// Controls without content of their own to stack or scroll.
const ATOMIC: &[&str] = &[
    "button",
    "checkbox",
    "combo_box",
    "link",
    "radio",
    "slider",
    "spin_button",
    "text_area",
    "text_box",
];

const MAX_NAME: usize = 40;

/// Find problems in a `tui-lipan.semantic/2` snapshot. Errors come first, then
/// warnings, each in rule and tree order.
pub(super) fn analyze(snapshot: &Value) -> Vec<Value> {
    if snapshot["schema"] != "tui-lipan.semantic/2" {
        // No findings would read as a clean bill of health.
        let none = json!({"x": 0, "y": 0, "w": 0, "h": 0});
        return vec![json!({
            "code": "unsupported_snapshot",
            "severity": "error",
            "id": null,
            "role": "application",
            "message": "Expected a tui-lipan.semantic/2 snapshot, so nothing was checked.",
            "bounds": none,
            "clipped_bounds": none,
        })];
    }
    let tree = Tree::new(&snapshot["root"]);
    let mut findings = Vec::new();
    tree.duplicate_ids(&mut findings);
    let reported = tree.focus(&mut findings);
    tree.hidden(&reported, &mut findings);
    tree.clipped(&mut findings);
    tree.cramped(&mut findings);
    tree.overlaps(&mut findings);
    tree.missing_ids(&mut findings);
    findings.sort_by_key(|finding| finding["severity"] != "error");
    findings
}

struct Node<'a> {
    json: &'a Value,
    role: &'a str,
    id: Option<&'a str>,
    name: Option<&'a str>,
    bounds: Rect,
    visible: Rect,
    overlay: Option<u64>,
    parent: Option<usize>,
    /// One past the last descendant. Nodes are stored in tree order.
    end: usize,
    /// The node or a container around it withholds its value.
    private: bool,
    /// Part of a composite control, which is reported as a whole.
    internal: bool,
}

impl Node<'_> {
    fn can(&self, action: &str) -> bool {
        self.json["actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|a| a == action))
    }

    fn is(&self, state: &str) -> bool {
        self.json[state] == true
    }

    /// Date and time pickers are groups that hold a value. A sensitive overlay
    /// has a redacted one whatever it contains.
    fn picker(&self) -> bool {
        self.role == "group" && self.json["value"]["sensitivity"] == "public"
    }

    fn control(&self) -> bool {
        !self.internal
            && self.is("enabled")
            && (self.picker() || CONTROLS.contains(&self.role))
            && self.json["actions"]
                .as_array()
                .is_some_and(|actions| !actions.is_empty())
    }

    fn clipped(&self) -> bool {
        self.bounds != self.visible
    }

    /// An empty list or viewport may size itself to nothing.
    fn empty_container(&self) -> bool {
        matches!(
            self.role,
            "list" | "menu" | "scroll_view" | "tab_list" | "table" | "tree"
        ) && self.json["children"].as_array().is_none_or(Vec::is_empty)
            && self.json["text"]["line_count"].as_u64().unwrap_or(0) == 0
    }

    /// Holds nothing that a user would see as a surface of its own.
    fn plain_layout(&self) -> bool {
        self.role == "group"
            && self.name.is_none()
            && self.json["actions"].as_array().is_none_or(Vec::is_empty)
    }

    fn finding(&self, code: &str, severity: &str, message: String) -> Value {
        let mut finding = json!({
            "code": code,
            "severity": severity,
            "id": self.id,
            "role": self.role,
            "message": message,
            "bounds": self.json["bounds"],
            "clipped_bounds": self.json["clipped_bounds"],
        });
        // A control without an ID is hard to find by position alone. Text is
        // content, and a private container may name its controls after a secret.
        if !self.private
            && !matches!(self.role, "text" | "heading")
            && let Some(name) = self.name
        {
            let name: String = name.chars().filter(|c| !c.is_control()).collect();
            let mut short: String = name.chars().take(MAX_NAME).collect();
            if short.len() < name.len() {
                short.push('…');
            }
            finding["name"] = short.into();
        }
        finding
    }
}

/// What cuts a clipped node.
enum Cut {
    /// A scrollable or custom viewport, which clips by design.
    Viewport,
    Ancestor(usize),
    Screen,
}

struct Tree<'a> {
    nodes: Vec<Node<'a>>,
    /// Stacking order of the topmost modal dialog.
    modal: Option<u64>,
}

impl<'a> Tree<'a> {
    fn new(root: &'a Value) -> Self {
        let mut nodes = Vec::new();
        collect(root, None, &mut nodes);
        let modal = nodes
            .iter()
            .filter(|node| node.is("modal") && !node.visible.is_empty())
            .filter_map(|node| node.overlay)
            .max();
        Self { nodes, modal }
    }

    fn ancestors(&self, index: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(self.nodes[index].parent, |&i| self.nodes[i].parent)
    }

    /// Whether an open modal keeps the user away from this node.
    fn behind_modal(&self, node: &Node) -> bool {
        self.modal.is_some() && node.overlay < self.modal
    }

    /// Controls that the user can reach, apart from any modal in front.
    fn controls(&self) -> impl Iterator<Item = (usize, &Node<'a>)> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.control() && !self.behind_modal(node))
    }

    fn cut(&self, index: usize) -> Cut {
        let node = &self.nodes[index];
        for i in self.ancestors(index) {
            let ancestor = &self.nodes[i];
            if ancestor.overlay != node.overlay || ancestor.parent.is_none() {
                break;
            }
            // Outside a viewport only the viewport itself can be at fault.
            if ancestor.can("scroll") || ancestor.role == "generic" {
                return Cut::Viewport;
            }
            if !contains(ancestor.bounds, node.bounds) {
                return Cut::Ancestor(i);
            }
        }
        Cut::Screen
    }

    fn duplicate_ids(&self, findings: &mut Vec<Value>) {
        let mut seen: HashMap<&str, (usize, usize)> = HashMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if let Some(id) = node.id {
                seen.entry(id).or_insert((index, 0)).1 += 1;
            }
        }
        let mut repeated: Vec<_> = seen.into_values().filter(|&(_, n)| n > 1).collect();
        repeated.sort_unstable();
        for (first, count) in repeated {
            let mut finding = self.nodes[first].finding(
                "duplicate_automation_id",
                "error",
                format!("{count} widgets share this automation ID. Give each its own."),
            );
            finding["count"] = count.into();
            findings.push(finding);
        }
    }

    /// Returns the focused nodes it reported.
    fn focus(&self, findings: &mut Vec<Value>) -> HashSet<usize> {
        let mut reported = HashSet::new();
        for (index, node) in self.nodes.iter().enumerate() {
            // A combo box and its text box have focus together.
            let inner = self.ancestors(index).any(|i| self.nodes[i].is("focused"));
            if !node.is("focused") || !node.visible.is_empty() {
                continue;
            }
            // Scrolling away from the focused control is fine.
            if !node.bounds.is_empty() && matches!(self.cut(index), Cut::Viewport) {
                continue;
            }
            reported.insert(index);
            if !inner {
                findings.push(
                    node.finding(
                        "focus_hidden",
                        "error",
                        "Has keyboard focus but no visible cells. Keep it on screen or move focus."
                            .into(),
                    ),
                );
            }
        }

        // The framework keeps Tab inside a modal, and sends it nowhere while
        // nothing in there has focus.
        let within = |node: &&Node| self.modal.is_some() && node.overlay >= self.modal;
        let mut inside = self.nodes.iter().filter(within);
        if inside.clone().any(|n| n.is("enabled") && n.can("focus"))
            && !inside.clone().any(|n| n.is("focused"))
            && let Some(dialog) = inside.find(|n| n.is("modal") && n.overlay == self.modal)
        {
            findings.push(
                dialog.finding(
                    "modal_without_focus",
                    "warning",
                    "Is open with focusable controls but none has focus, so Tab may not reach them. \
                     Request focus inside it."
                        .into(),
                ),
            );
        }
        reported
    }

    /// Controls with no visible cells, one finding per container. Text loses
    /// out all over a small screen, so it gets one finding per layer.
    fn hidden(&self, reported: &HashSet<usize>, findings: &mut Vec<Value>) {
        // By the nearest ancestor that still shows.
        let mut controls: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        let mut covered = 0;
        for (index, node) in self.controls() {
            if index < covered
                || !node.visible.is_empty()
                || node.empty_container()
                || self.scrolled_off(index)
            {
                continue;
            }
            covered = node.end;
            if !reported.contains(&index) {
                let container = self.shown_ancestor(index);
                controls.entry(container).or_default().push(index);
            }
        }
        let mut texts: BTreeMap<Option<u64>, Vec<usize>> = BTreeMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if matches!(node.role, "text" | "heading")
                && node.visible.is_empty()
                && node.name.is_some_and(|name| !name.trim().is_empty())
                && !node.internal
                && !self.behind_modal(node)
                && !controls.contains_key(&self.shown_ancestor(index))
                && !self.scrolled_off(index)
            {
                texts.entry(node.overlay).or_default().push(index);
            }
        }

        for (container, members) in controls {
            // A hidden container can be a collapsed pane. One that shows has
            // left these controls behind.
            let squeezed = members.iter().any(|&i| self.nodes[i].parent == container);
            let message = match members.len() {
                1 => "Is enabled but has no visible cells.".into(),
                n => format!("Is the first of {n} enabled controls here with no visible cells."),
            } + " Make room, let the container scroll or leave them out at this size.";
            let severity = if squeezed { "error" } else { "warning" };
            findings.push(self.grouped("hidden_control", severity, message, container, &members));
        }
        for members in texts.into_values() {
            let container = self.shown_ancestor(members[0]);
            let message = match members.len() {
                1 => "Text has no visible cells at this size.".into(),
                n => format!("Is the first of {n} texts with no visible cells at this size."),
            };
            findings.push(self.grouped("hidden_text", "warning", message, container, &members));
        }
    }

    fn grouped(
        &self,
        code: &str,
        severity: &str,
        message: String,
        container: Option<usize>,
        members: &[usize],
    ) -> Value {
        let mut finding = self.nodes[members[0]].finding(code, severity, message);
        finding["count"] = members.len().into();
        finding["container"] = self.related(container);
        finding
    }

    fn related(&self, index: Option<usize>) -> Value {
        index.map_or(Value::Null, |index| {
            let node = &self.nodes[index];
            json!({"id": node.id, "role": node.role, "bounds": node.json["bounds"]})
        })
    }

    fn shown_ancestor(&self, index: usize) -> Option<usize> {
        self.ancestors(index)
            .find(|&i| !self.nodes[i].visible.is_empty())
    }

    fn scrolled_off(&self, index: usize) -> bool {
        !self.nodes[index].bounds.is_empty() && matches!(self.cut(index), Cut::Viewport)
    }

    fn clipped(&self, findings: &mut Vec<Value>) {
        let mut covered = 0;
        for (index, node) in self.controls() {
            if index < covered || node.visible.is_empty() || !node.clipped() {
                continue;
            }
            let (by, edge) = match self.cut(index) {
                Cut::Viewport => continue,
                Cut::Ancestor(i) => (Some(i), "its container"),
                Cut::Screen => (None, "the screen"),
            };
            let Rect { w, h, .. } = node.bounds;
            let mut finding = node.finding(
                "clipped_control",
                "warning",
                format!(
                    "Shows {}x{} of {w}x{h} cells. The rest is outside {edge}.",
                    node.visible.w, node.visible.h
                ),
            );
            finding["container"] = self.related(by);
            findings.push(finding);
            covered = node.end;
        }
    }

    /// Controls narrower than their name. The snapshot has no separate label.
    fn cramped(&self, findings: &mut Vec<Value>) {
        let too_long = |node: &Node| {
            matches!(node.role, "button" | "checkbox" | "radio")
                && !node.bounds.is_empty()
                && node.name.map_or(0, min_width) > node.bounds.w.into()
        };
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for (index, node) in self.controls() {
            if !too_long(node) || node.clipped() {
                continue;
            }
            // Calendar days and icon rows are equally narrow by design.
            let uniform = node.parent.is_some_and(|parent| {
                self.children(parent).any(|i| {
                    let peer = &self.nodes[i];
                    i != index
                        && peer.role == node.role
                        && peer.bounds.w == node.bounds.w
                        && too_long(peer)
                })
            });
            if uniform {
                continue;
            }
            let same = groups.iter_mut().find(|(first, _)| {
                let first = &self.nodes[*first];
                node.id.is_none()
                    && first.id.is_none()
                    && (first.role, first.name) == (node.role, node.name)
            });
            match same {
                Some((_, count)) => *count += 1,
                None => groups.push((index, 1)),
            }
        }
        for (index, count) in groups {
            let node = &self.nodes[index];
            let width = node.bounds.w;
            let mut finding = node.finding(
                "name_does_not_fit",
                "warning",
                format!(
                    "Is {width} wide, too narrow for its name. Ignore this if the name is only \
                     for accessibility, as on an icon button."
                ),
            );
            finding["count"] = count.into();
            // The length of a name can say something about a secret too.
            if !node.private {
                finding["name_width"] = node.name.map_or(0, min_width).into();
            }
            findings.push(finding);
        }
    }

    fn children(&self, parent: usize) -> impl Iterator<Item = usize> {
        let within: Range<usize> = parent + 1..self.nodes[parent].end;
        std::iter::successors(Some(within.start), |&i| Some(self.nodes.get(i)?.end))
            .take_while(move |i| within.contains(i))
    }

    fn overlaps(&self, findings: &mut Vec<Value>) {
        let mut shown: Vec<usize> = Vec::new();
        for (index, node) in self.controls() {
            if node.visible.is_empty() || !ATOMIC.contains(&node.role) {
                continue;
            }
            // Report a control once, against the one it shares most with.
            let worst = shown
                .iter()
                .map(|&below| (below, self.nodes[below].visible.intersection(&node.visible)))
                .filter(|&(below, shared)| {
                    !shared.is_empty()
                        && self.nodes[below].overlay == node.overlay
                        && self.same_surface(below, index)
                })
                .max_by_key(|&(below, shared)| (area(shared), std::cmp::Reverse(below)));
            shown.push(index);
            if let Some((below, shared)) = worst {
                let other = &self.nodes[below];
                let whole = shared == node.visible || shared == other.visible;
                let mut finding = node.finding(
                    "overlapping_controls",
                    if whole { "error" } else { "warning" },
                    format!(
                        "Shares {}x{} cells with another enabled {}. A click there reaches only \
                         one of them.",
                        shared.w,
                        shared.h,
                        other.role.replace('_', " ")
                    ),
                );
                finding["related"] = self.related(Some(below));
                findings.push(finding);
            }
        }
    }

    /// Whether only plain layout separates two controls. A window or card that
    /// floats over others has a name or actions.
    fn same_surface(&self, earlier: usize, later: usize) -> bool {
        let Some(common) = self
            .ancestors(later)
            .find(|&i| (i..self.nodes[i].end).contains(&earlier))
        else {
            return false;
        };
        [earlier, later].into_iter().all(|index| {
            self.ancestors(index)
                .take_while(|&i| i != common)
                .all(|i| self.nodes[i].plain_layout())
        })
    }

    /// Controls that neither an ID nor `@role=Name` selects.
    fn missing_ids(&self, findings: &mut Vec<Value>) {
        let mut matches: HashMap<(&str, Option<&str>), usize> = HashMap::new();
        for node in &self.nodes {
            *matches.entry((node.role, node.name)).or_default() += 1;
            if node.name.is_some() {
                // `@role` alone also matches the named ones.
                *matches.entry((node.role, None)).or_default() += 1;
            }
        }
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for (index, node) in self.controls() {
            if node.id.is_some()
                || matches[&(node.role, node.name)] < 2
                || self.wrapper_has_id(index)
            {
                continue;
            }
            let same = groups.iter_mut().find(|(first, _)| {
                let first = &self.nodes[*first];
                (first.role, first.name) == (node.role, node.name)
            });
            match same {
                Some((_, count)) => *count += 1,
                None => groups.push((index, 1)),
            }
        }
        for (index, count) in groups {
            let node = &self.nodes[index];
            let total = matches[&(node.role, node.name)];
            let shared = if node.name.is_some() {
                "role and name"
            } else {
                "role, and this one has no name"
            };
            let mut finding = node.finding(
                "missing_automation_id",
                "warning",
                format!(
                    "Cannot be selected on its own. {total} widgets share its {shared}. \
                     Add .automation_id(…)."
                ),
            );
            finding["count"] = count.into();
            findings.push(finding);
        }
    }

    /// An ID on a wrapper around a single control selects that control.
    fn wrapper_has_id(&self, index: usize) -> bool {
        self.ancestors(index)
            .take_while(|&i| {
                (i..self.nodes[i].end)
                    .filter(|&n| self.nodes[n].control())
                    .nth(1)
                    .is_none()
            })
            .any(|i| self.nodes[i].id.is_some())
    }
}

fn collect<'a>(json: &'a Value, parent: Option<usize>, nodes: &mut Vec<Node<'a>>) {
    let children = json["children"].as_array().into_iter().flatten();
    let index = nodes.len();
    let (Some(role), Some(bounds), Some(visible)) = (
        json["role"].as_str(),
        rect(&json["bounds"]),
        rect(&json["clipped_bounds"]),
    ) else {
        return;
    };
    let around = parent.map(|parent| &nodes[parent]);
    let private = around.is_some_and(|node| node.private)
        || (!json["value"].is_null() && json["value"]["sensitivity"] != "public");
    // Radio options are real widgets. Other controls draw or place their parts.
    let internal = around.is_some_and(|node| {
        node.internal
            || node.picker()
            || (CONTROLS.contains(&node.role) && node.role != "scroll_view")
    });
    nodes.push(Node {
        json,
        role,
        id: json["automation_id"].as_str(),
        name: json["name"].as_str().filter(|name| !name.is_empty()),
        bounds,
        visible,
        overlay: json["overlay_order"].as_u64(),
        parent,
        end: index + 1,
        private,
        internal,
    });
    for child in children {
        collect(child, Some(index), nodes);
    }
    nodes[index].end = nodes.len();
}

fn rect(value: &Value) -> Option<Rect> {
    Some(Rect {
        x: value["x"].as_i64()?.try_into().ok()?,
        y: value["y"].as_i64()?.try_into().ok()?,
        w: value["w"].as_u64()?.try_into().ok()?,
        h: value["h"].as_u64()?.try_into().ok()?,
    })
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer.intersection(&inner) == inner
}

fn area(rect: Rect) -> u32 {
    u32::from(rect.w) * u32::from(rect.h)
}

/// The fewest cells a name can take. Characters of uncertain width count as
/// none, so a name is never called too long by mistake.
fn min_width(name: &str) -> usize {
    name.trim()
        .chars()
        .map(|c| match c {
            ' '..='~' | '\u{c0}'..='\u{2ff}' | '\u{370}'..='\u{482}' | '\u{48a}'..='\u{52f}' => 1,
            '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' => 2,
            '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' => 2,
            _ => 0,
        })
        .sum()
}
