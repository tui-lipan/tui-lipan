//! Application-owned authorization for the restricted live control socket.

use std::{any::Any, cell::Cell, collections::HashMap};

use super::{AutomationId, SemanticAction, SemanticRole};
use crate::core::component::{Component, Context, RuntimeId};

/// Access to the live app through [`App::mcp`](crate::App::mcp).
///
/// Nothing is visible or actionable by default. Give each exposed control a
/// unique automation ID. The optional approval callback runs on the UI thread.
#[derive(Default)]
pub struct McpPolicy {
    pub(crate) controls: HashMap<AutomationId, Vec<SemanticAction>>,
    decide: Option<Box<Approval>>,
}

type Approval = dyn Fn(&McpRequest<'_>) -> McpDecision;

/// A resolved, permitted target awaiting the application's final decision.
#[non_exhaustive]
pub struct McpRequest<'a> {
    /// Stable app identity, even when the client used a name.
    pub id: &'a AutomationId,
    /// Accessible name in the current semantic tree.
    pub name: Option<&'a str>,
    /// Current semantic role.
    pub role: SemanticRole,
    /// Requested operation.
    pub action: SemanticAction,
    /// Exact proposed replacement for a text edit.
    pub text: Option<&'a str>,
}

/// The application's response to one proposed agent action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum McpDecision {
    /// Execute this request now.
    Allow,
    /// Reject the request without dispatching input.
    #[default]
    Deny,
    /// Refuse this attempt and ask the client to retry after local approval.
    /// No action is queued. The app owns the approval state.
    RequireApproval,
}

impl McpPolicy {
    /// Start with an empty allowlist.
    pub fn new() -> Self {
        Self::default()
    }

    /// Expose a single node for inspection. Children need separate grants.
    /// Masked and sensitive nodes disclose only their ID and redaction marker.
    pub fn expose(mut self, id: impl Into<AutomationId>) -> Self {
        self.controls.entry(id.into()).or_default();
        self
    }

    /// Expose a node and allow one action, subject to live checks and approval.
    ///
    /// Supports Click on buttons, Toggle on checkboxes, SetValue on text
    /// editors, and Focus on those controls. Other actions fail closed.
    pub fn allow(mut self, id: impl Into<AutomationId>, action: SemanticAction) -> Self {
        let actions = self.controls.entry(id.into()).or_default();
        if !actions.contains(&action) {
            actions.push(action);
        }
        self
    }

    /// Check every proposed action after resolving the target and arguments.
    /// Do not block the UI thread waiting for a user decision. Return
    /// [`McpDecision::RequireApproval`] and verify a local grant on retry.
    pub fn approve_with(
        mut self,
        decide: impl Fn(&McpRequest<'_>) -> McpDecision + 'static,
    ) -> Self {
        self.decide = Some(Box::new(decide));
        self
    }

    pub(crate) fn approve(&self, request: &McpRequest<'_>) -> McpDecision {
        self.decide
            .as_ref()
            .map_or(McpDecision::Allow, |f| f(request))
    }
}

// Tag individual Link messages. A drain can interleave unrelated native input,
// command replies and messages from other runtimes on the same thread.
thread_local! {
    static AGENT: Cell<Option<RuntimeId>> = const { Cell::new(None) };
}

impl<C: Component> Context<C> {
    /// Whether this callback or update was caused by an MCP action.
    ///
    /// Synchronous Link messages inherit the origin. Carry it explicitly in
    /// your own messages when launching background commands.
    pub fn is_agent_action(&self) -> bool {
        AGENT.get() == Some(self.env().runtime_id)
    }
}

pub(crate) struct AgentScope(Option<RuntimeId>);

impl AgentScope {
    pub(crate) fn enter(id: RuntimeId) -> Self {
        Self(AGENT.replace(Some(id)))
    }
}

impl Drop for AgentScope {
    fn drop(&mut self) {
        AGENT.set(self.0);
    }
}

struct AgentMessage(Box<dyn Any>);

pub(crate) fn tag_message(id: RuntimeId, msg: Box<dyn Any>) -> Box<dyn Any> {
    if AGENT.get() == Some(id) {
        Box::new(AgentMessage(msg))
    } else {
        msg
    }
}

pub(crate) fn message_origin(id: RuntimeId, msg: Box<dyn Any>) -> (AgentScope, Box<dyn Any>) {
    match msg.downcast::<AgentMessage>() {
        Ok(agent) => (AgentScope::enter(id), agent.0),
        Err(msg) => (AgentScope(AGENT.replace(None)), msg),
    }
}
