//! Restricted control endpoint. Never compile client text as an action script.

use std::sync::atomic::Ordering;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    AppRunner, DirtyTracker,
    control::{self, ControlReply, ControlRequest},
};
use crate::automation::{click_point, mcp::AgentScope};
use crate::core::event::{MouseButton, MouseKind};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::{
    AutomationId, AutomationStep, Component, KeyMods, McpDecision, McpPolicy, McpRequest,
    MouseEvent, SemanticAction, SemanticNode, ValueSensitivity,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: Option<String>,
    name: Option<String>,
    action: String,
    text: Option<String>,
}

fn verb(action: SemanticAction) -> Option<&'static str> {
    match action {
        SemanticAction::Click => Some("click"),
        SemanticAction::Toggle => Some("toggle"),
        SemanticAction::Focus => Some("focus"),
        SemanticAction::SetValue => Some("set_text"),
        _ => None,
    }
}

fn error(code: &'static str) -> ControlReply {
    ControlReply::Err {
        code,
        message: code.into(),
    }
}

struct Target<'a> {
    id: &'a AutomationId,
    node: &'a SemanticNode,
    grants: &'a [SemanticAction],
    redacted: bool,
}

fn collect<'a>(node: &'a SemanticNode, policy: &'a McpPolicy, out: &mut Vec<Target<'a>>) {
    let redacted = node
        .value
        .as_ref()
        .is_some_and(|v| v.sensitivity != ValueSensitivity::Public);
    if let Some(id) = &node.automation_id
        && let Some(grants) = policy.controls.get(id)
    {
        out.push(Target {
            id,
            node,
            grants,
            redacted,
        });
    }
    if !redacted {
        for child in &node.children {
            collect(child, policy, out);
        }
    }
}

impl Target<'_> {
    /// The control's own name. One it borrows from its content belongs to a child that the policy
    /// may not list.
    fn name(&self) -> Option<&str> {
        let name = self.node.name.as_deref();
        name.filter(|_| !self.node.name_is_borrowed)
    }

    fn matches(&self, action: &Action) -> bool {
        !self.redacted
            && match (&action.id, &action.name) {
                (Some(id), None) => self.id.as_ref() == id,
                (None, Some(name)) => !name.is_empty() && self.name() == Some(name),
                _ => false,
            }
    }

    // Only a concrete control that owns this exact ID can receive an action.
    // In particular, never follow a wrapper's inherited child action or
    // redispatch an approved press through global key / pointer routing.
    fn resolve(&self, tree: &NodeTree, action: SemanticAction) -> Option<NodeId> {
        let node = self.node;
        if self.redacted
            // Nothing here goes through the pointer, so `covered` does not matter.
            || !node.enabled
            || !node.in_view
            || !self.grants.contains(&action)
            || !node.actions.contains(&action)
        {
            return None;
        }
        let id = node.runtime_node.filter(|&id| tree.is_valid(id))?;
        let target = tree.node(id);
        if target.automation_id.as_ref() != Some(self.id)
            || tree
                .top_capturing_overlay()
                .is_some_and(|root| !tree.is_descendant(root.id, id))
        {
            return None;
        }
        let (x, y) = click_point(node.clipped_bounds);
        let (px, py) = (u16::try_from(x).ok()?, u16::try_from(y).ok()?);
        if tree.hit_test(x, y) != Some(id)
            || tree.scrollbar_target_at(x, y).is_some()
            || crate::app::input::mouse::resolve_left_click_target(tree, id, px, py, KeyMods::NONE)
                != id
        {
            return None;
        }
        let supported = match (&target.kind, action) {
            (NodeKind::Button(b), SemanticAction::Click) => b.on_click.is_some(),
            (NodeKind::Checkbox(c), SemanticAction::Toggle) => c.on_toggle.is_some(),
            (NodeKind::Input(i), SemanticAction::SetValue) => !i.read_only && i.on_change.is_some(),
            (NodeKind::TextArea(t), SemanticAction::SetValue) => {
                !t.read_only && t.on_change.is_some()
            }
            (
                NodeKind::Button(_)
                | NodeKind::Checkbox(_)
                | NodeKind::Input(_)
                | NodeKind::TextArea(_),
                SemanticAction::Focus,
            ) => target.is_focusable(),
            _ => false,
        };
        supported.then_some(id)
    }

    fn authorize(
        &self,
        tree: &NodeTree,
        policy: &McpPolicy,
        args: &Action,
    ) -> Result<(NodeId, SemanticAction), &'static str> {
        let action = self
            .grants
            .iter()
            .copied()
            .find(|&action| verb(action) == Some(args.action.as_str()))
            .ok_or("DENIED")?;
        let id = self.resolve(tree, action).ok_or("UNAVAILABLE")?;
        if (action == SemanticAction::SetValue) != args.text.is_some()
            || args.text.as_ref().is_some_and(|text| {
                let multiline = matches!(tree.node(id).kind, NodeKind::TextArea(_));
                text.chars()
                    .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\t')))
            })
        {
            return Err("INVALID_ARGUMENTS");
        }
        match policy.approve(&McpRequest {
            id: self.id,
            name: self.name(),
            role: self.node.role,
            action,
            text: args.text.as_deref(),
        }) {
            McpDecision::Deny => return Err("DENIED"),
            McpDecision::RequireApproval => return Err("APPROVAL_REQUIRED"),
            McpDecision::Allow => {}
        }
        Ok((id, action))
    }

    fn inspect(&self, tree: &NodeTree) -> Value {
        if self.redacted {
            return json!({"id": self.id.as_ref(), "redacted": true});
        }
        let node = self.node;
        let actions: Vec<_> = self
            .grants
            .iter()
            .copied()
            .filter(|&action| self.resolve(tree, action).is_some())
            .filter_map(verb)
            .collect();
        json!({
            "id": self.id.as_ref(), "role": format!("{:?}", node.role),
            "name": self.name(), "value": node.value.as_ref().and_then(|v| v.text.as_ref()),
            "enabled": node.enabled, "focused": node.focused, "in_view": node.in_view,
            "checked": node.checked.map(|c| format!("{c:?}")),
            "selected": node.selected, "expanded": node.expanded, "actions": actions,
        })
    }
}

impl<C: Component> AppRunner<C> {
    pub(super) fn handle_mcp(&mut self, request: ControlRequest) -> bool {
        let mut dirty = false;
        let reply = match request.command.as_str() {
            "hello" => ControlReply::Ok(br#"{"protocol":1,"mcp":1}"#.to_vec()),
            "ping" => ControlReply::Ok(b"pong".to_vec()),
            "mcp inspect" => self.mcp_inspect(),
            command => match command.strip_prefix("mcp act ") {
                Some(args) => self
                    .mcp_act(args, &request, &mut dirty)
                    .unwrap_or_else(error),
                None => error("DENIED"),
            },
        };
        let _ = request.reply.send(reply);
        dirty
    }

    fn mcp_inspect(&self) -> ControlReply {
        let Some(policy) = &self.mcp else {
            return error("DENIED");
        };
        if self.core.duplicate_automation_id().is_some() {
            return error("UNAVAILABLE");
        }
        let tree = self.core.semantic_tree(self.focus.focused);
        let mut targets = Vec::new();
        collect(&tree.root, policy, &mut targets);
        let controls: Vec<_> = targets.iter().map(|t| t.inspect(&self.core.tree)).collect();
        let data = json!({"generation": tree.generation, "controls": controls}).to_string();
        if data.len() > control::MAX_RESPONSE_BYTES {
            return error("RESPONSE_TOO_LARGE");
        }
        ControlReply::Ok(data.into_bytes())
    }

    fn mcp_act(
        &mut self,
        args: &str,
        request: &ControlRequest,
        dirty: &mut bool,
    ) -> Result<ControlReply, &'static str> {
        let args: Action = serde_json::from_str(args).map_err(|_| "INVALID_ARGUMENTS")?;
        // Commit any queued native changes before selecting and authorizing.
        let drain = AutomationStep::drain_ready();
        self.control_action(
            &drain,
            self.core.viewport(),
            request.deadline,
            &request.cancelled,
        )
        .map_err(|_| "UNAVAILABLE")?;
        let policy = self.mcp.as_ref().ok_or("DENIED")?;
        let tree = self.core.semantic_tree(self.focus.focused);
        let mut targets = Vec::new();
        collect(&tree.root, policy, &mut targets);
        let mut matches = targets.iter().filter(|t| t.matches(&args));
        let target = matches.next().ok_or("UNAVAILABLE")?;
        if matches.next().is_some() {
            return Err("AMBIGUOUS_NAME");
        }
        let (id, action) = target.authorize(&self.core.tree, policy, &args)?;
        if request.cancelled.load(Ordering::Acquire)
            || std::time::Instant::now() >= request.deadline
        {
            return Err("EXPIRED");
        }
        let applied = target.id.clone();
        let bounds = target.node.clipped_bounds;
        self.dispatch_mcp(id, bounds, action, args.text)?;
        *dirty = true;
        self.control_action(
            &drain,
            self.core.viewport(),
            request.deadline,
            &request.cancelled,
        )
        .map_err(|_| "OUTCOME_UNKNOWN")?;
        Ok(ControlReply::Ok(
            json!({"applied": true, "id": applied.as_ref()})
                .to_string()
                .into_bytes(),
        ))
    }

    fn dispatch_mcp(
        &mut self,
        id: NodeId,
        bounds: crate::Rect,
        action: SemanticAction,
        text: Option<String>,
    ) -> Result<(), &'static str> {
        let _origin = AgentScope::enter(self.core.ctx.env().runtime_id);
        let mut changes = DirtyTracker::default();
        match (&self.core.tree.node(id).kind, action) {
            (NodeKind::Button(button), SemanticAction::Click) => {
                let (x, y) = click_point(bounds);
                button
                    .on_click
                    .as_ref()
                    .ok_or("UNAVAILABLE")?
                    .emit(MouseEvent {
                        kind: MouseKind::Up(MouseButton::Left),
                        x: x as u16,
                        y: y as u16,
                        mods: KeyMods::NONE,
                    });
            }
            (NodeKind::Checkbox(checkbox), SemanticAction::Toggle) => {
                checkbox
                    .on_toggle
                    .as_ref()
                    .ok_or("UNAVAILABLE")?
                    .emit(crate::CheckboxEvent {
                        state: checkbox.state.toggle(),
                    });
            }
            (_, SemanticAction::Focus) => self.focus_semantic_node(id, &mut changes),
            (_, SemanticAction::SetValue) => {
                self.set_semantic_text_value(id, text.ok_or("INVALID_ARGUMENTS")?, &mut changes)
            }
            _ => return Err("DENIED"),
        }
        Ok(())
    }
}
