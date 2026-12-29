//! Typed automation contracts and in-process sessions.

mod audit;
mod checkpoint;
mod identity;
#[cfg(all(unix, feature = "mcp"))]
pub(crate) mod mcp;
#[cfg(all(unix, feature = "mcp"))]
pub use mcp::{McpDecision, McpPolicy, McpRequest};
mod operation;
mod selector;
mod semantic;
#[cfg(feature = "native-pane")]
pub(crate) use semantic::PaneNode;
mod session;

pub use audit::{
    AccessibilityAuditOptions, AccessibilityAuditReport, AccessibilityFinding,
    AccessibilityFindingCode, AccessibilityNodeRef, AccessibilitySeverity,
};

pub use checkpoint::{
    Checkpoint, CheckpointArtifact, CheckpointBaseline, CheckpointFormat, CheckpointSink,
};
pub use identity::{AutomationId, AutomationIdError};
pub use operation::{
    AutomationError, AutomationScrollDirection, AutomationStep, AutomationStepResult, ClockMode,
    FocusDirection, IdleReport, WaitCondition,
};
pub use selector::{Selector, SelectorMatch};
pub use semantic::{
    SemanticAction, SemanticChecked, SemanticIter, SemanticLive, SemanticNode, SemanticNodeId,
    SemanticRange, SemanticRole, SemanticTable, SemanticText, SemanticTextLine,
    SemanticTextPosition, SemanticTree, SemanticValue, ValueSensitivity,
};
pub use session::{AutomationOptions, AutomationSession, AutomationSnapshot};

#[cfg(all(any(unix, test), feature = "ui-snapshot-json"))]
pub(crate) use checkpoint::semantic_json;
pub(crate) use checkpoint::{semantic_markdown, validate_checkpoint_name};
pub(crate) use operation::{AutomationStepKind, PointerTarget};
pub(crate) use selector::resolve as resolve_selector;
pub(crate) use semantic::{
    click_point, project_draggable_tab_bar_children, project_semantic_tree, project_table_semantics,
};
pub(crate) use session::evaluate_wait_condition;
