//! Only public, visible controls can opt into focus and activation.
use super::*;
use serde::{Deserialize, Serialize};

const FOCUS: u8 = 1;
const CLICK: u8 = 2;
const TOGGLE: u8 = 4;
const MAX_DEPTH: usize = 20;
const MAX_NODES: usize = 256;
const MAX_TEXT: usize = 24 * 1024;

#[derive(Serialize, Deserialize)]
pub(crate) struct PaneNode {
    id: u64,
    role: SemanticRole,
    name: Option<String>,
    value: Option<String>,
    rect: (i16, i16, u16, u16),
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    masked: bool,
    #[serde(default, skip_serializing_if = "no_actions")]
    actions: u8,
    focused: bool,
    enabled: bool,
    selected: Option<bool>,
    expanded: Option<bool>,
    checked: Option<SemanticChecked>,
    children: Vec<Self>,
}

fn no_actions(actions: &u8) -> bool {
    *actions == 0
}

impl PaneNode {
    pub(crate) fn outline(tree: &SemanticTree, interactive: bool) -> Option<Vec<Self>> {
        fn collect(
            nodes: &[SemanticNode],
            depth: usize,
            interactive: bool,
            left: &mut usize,
            bytes: &mut usize,
        ) -> Option<Vec<PaneNode>> {
            let mut out = Vec::new();
            for node in nodes {
                if !node.in_view {
                    continue;
                }
                if depth >= MAX_DEPTH {
                    return None;
                }
                *left = left.checked_sub(1)?;
                let masked = node.text.as_ref().is_some_and(|text| text.masked)
                    || node
                        .value
                        .as_ref()
                        .is_some_and(|v| v.sensitivity == ValueSensitivity::Masked);
                let private = node
                    .value
                    .as_ref()
                    .is_some_and(|v| v.sensitivity != ValueSensitivity::Public)
                    || masked;
                let name = node
                    .name
                    .as_deref()
                    .filter(|_| !private || !node.name_is_borrowed);
                // Text controls expose their entire buffer as a public value
                // for in-process accessibility, including lines outside the pane.
                let value = node
                    .value
                    .as_ref()
                    .filter(|_| !private && node.text.is_none())
                    .and_then(|v| v.text.as_deref());
                *bytes = bytes
                    .checked_sub(name.map_or(0, str::len))?
                    .checked_sub(value.map_or(0, str::len))?;
                let mut actions = 0;
                if interactive && !private && node.actionable {
                    for action in &node.actions {
                        actions |= match action {
                            SemanticAction::Focus => FOCUS,
                            SemanticAction::Click => CLICK,
                            SemanticAction::Toggle => TOGGLE,
                            _ => 0,
                        };
                    }
                }
                let r = node.clipped_bounds;
                out.push(PaneNode {
                    id: node.id.raw(),
                    role: node.role,
                    name: name.map(str::to_owned),
                    value: value.map(str::to_owned),
                    rect: (r.x, r.y, r.w, r.h),
                    masked,
                    actions,
                    focused: node.focused,
                    enabled: node.enabled,
                    selected: node.selected,
                    expanded: node.expanded,
                    checked: node.checked,
                    children: if private {
                        Vec::new()
                    } else {
                        collect(&node.children, depth + 1, interactive, left, bytes)?
                    },
                });
            }
            Some(out)
        }
        let mut left = MAX_NODES;
        let mut bytes = MAX_TEXT;
        collect(&tree.root.children, 0, interactive, &mut left, &mut bytes)
    }

    #[cfg(any(unix, feature = "terminal"))]
    pub(crate) fn allows(nodes: &[Self], action: &crate::host::HostSemanticAction) -> bool {
        use crate::host::HostSemanticActionKind;
        nodes.iter().any(|node| {
            if node.id == action.target.raw() {
                match action.kind {
                    HostSemanticActionKind::Focus => node.actions & FOCUS != 0,
                    HostSemanticActionKind::Activate => node.actions & (CLICK | TOGGLE) != 0,
                    _ => false,
                }
            } else {
                Self::allows(&node.children, action)
            }
        })
    }

    pub(crate) fn valid(nodes: &[Self]) -> bool {
        fn check(
            nodes: &[PaneNode],
            depth: usize,
            seen: &mut HashSet<u64>,
            focus: &mut bool,
        ) -> bool {
            nodes.iter().all(|n| {
                depth < MAX_DEPTH
                    && seen.len() < MAX_NODES
                    && (!n.masked || (n.value.is_none() && n.children.is_empty()))
                    && (n.actions == 0
                        || n.enabled && !n.masked && n.actions & !(FOCUS | CLICK | TOGGLE) == 0)
                    && seen.insert(n.id)
                    && (!n.focused || !std::mem::replace(focus, true))
                    && check(&n.children, depth + 1, seen, focus)
            })
        }
        check(nodes, 0, &mut HashSet::new(), &mut false)
    }
}

#[cfg(feature = "terminal")]
impl SemanticTree {
    pub(crate) fn attach_pane(
        &mut self,
        terminal: NodeId,
        namespace: u64,
        origin: Rect,
        clip: Rect,
        nodes: &[PaneNode],
        on_actionable: Option<&mut dyn FnMut(SemanticNodeId, SemanticNodeId)>,
    ) {
        fn find(node: &mut SemanticNode, id: NodeId) -> Option<&mut SemanticNode> {
            if node.runtime_node == Some(id) && node.role == SemanticRole::Terminal {
                return Some(node);
            }
            node.children.iter_mut().find_map(|n| find(n, id))
        }

        let mut used: HashSet<_> = self.nodes().map(|n| n.id.raw()).collect();
        let Some(parent) = find(&mut self.root, terminal) else {
            return;
        };
        if nodes.is_empty()
            || parent
                .value
                .as_ref()
                .is_some_and(|v| v.sensitivity != ValueSensitivity::Public)
        {
            return;
        }
        let mut projection = Projection {
            used: &mut used,
            origin,
            namespace,
            terminal,
            overlay: parent.overlay_order,
            focused: parent.focused,
            enabled: parent.enabled,
            on_actionable,
        };
        let children = projection.children(nodes, clip.intersection(&parent.clipped_bounds));
        if !children.is_empty() {
            parent.focused = projection.focused;
            parent.children = children;
            // Do not speak the terminal's underlying screen a second time.
            parent.text = None;
            parent.value = None;
        }
    }
}

#[cfg(feature = "terminal")]
struct Projection<'a, 'b> {
    on_actionable: Option<&'b mut dyn FnMut(SemanticNodeId, SemanticNodeId)>,
    used: &'a mut HashSet<u64>,
    origin: Rect,
    namespace: u64,
    terminal: NodeId,
    overlay: Option<u64>,
    focused: bool,
    enabled: bool,
}

#[cfg(feature = "terminal")]
impl Projection<'_, '_> {
    fn children(&mut self, nodes: &[PaneNode], clip: Rect) -> Vec<SemanticNode> {
        static HASH: OnceLock<RandomState> = OnceLock::new();
        nodes
            .iter()
            .filter_map(|n| {
                let (x, y, w, h) = n.rect;
                let bounds = Rect {
                    x: self.origin.x.saturating_add(x),
                    y: self.origin.y.saturating_add(y),
                    w,
                    h,
                };
                let visible = bounds.intersection(&clip);
                if visible.w == 0 || visible.h == 0 {
                    return None;
                }
                let key = HASH
                    .get_or_init(RandomState::new)
                    .hash_one((self.namespace, n.id));
                let id = alloc_unique_id(key | SemanticNodeId::ITEM, self.used);
                let mut actions = Vec::new();
                if self.enabled
                    && n.actions != 0
                    && let Some(record) = &mut self.on_actionable
                {
                    for (flag, action) in [
                        (FOCUS, SemanticAction::Focus),
                        (CLICK, SemanticAction::Click),
                        (TOGGLE, SemanticAction::Toggle),
                    ] {
                        if n.actions & flag != 0 {
                            actions.push(action);
                        }
                    }
                    record(id, SemanticNodeId(n.id));
                }
                let mut node = synthetic_node(
                    id,
                    n.role,
                    n.name.clone(),
                    n.selected,
                    bounds,
                    clip,
                    clip,
                    self.enabled && n.enabled,
                    actions,
                    self.terminal,
                    self.overlay,
                    vec![],
                );
                node.runtime_node = None;
                node.pointer_node = None;
                node.value = if n.masked {
                    Some(SemanticValue::redacted(ValueSensitivity::Masked))
                } else {
                    n.value.clone().map(SemanticValue::public)
                };
                node.expanded = n.expanded;
                node.checked = n.checked;
                node.focused = n.focused && std::mem::take(&mut self.focused);
                node.children = self.children(&n.children, clip);
                Some(node)
            })
            .collect()
    }
}
