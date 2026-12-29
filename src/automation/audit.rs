//! Opt-in accessibility and semantic consistency auditing for [`SemanticTree`].
//!
//! Auditing runs on demand against a committed [`SemanticTree`] (or directly via
//! [`TestBackend::audit_accessibility`](crate::TestBackend::audit_accessibility)) and returns
//! typed, actionable findings identified by stable [`SemanticNodeId`] and optional
//! [`AutomationId`].
//!
//! # Privacy
//!
//! Reports never include node values, text lines, descriptions, numeric ranges, or accessible
//! names. Callers that hold the [`SemanticTree`] can inspect a reported node by its stable
//! [`SemanticNodeId`] via [`SemanticTree::node`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::style::Rect;

use super::semantic::is_sensitive;
use super::{
    AutomationId, SemanticAction, SemanticLive, SemanticNode, SemanticNodeId, SemanticRange,
    SemanticRole, SemanticTree,
};

/// Severity of an [`AccessibilityFinding`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum AccessibilitySeverity {
    /// Potential accessibility issue that warrants review.
    Warning,
    /// Definite accessibility, identity, focus, or semantic contract defect.
    Error,
}

impl AccessibilitySeverity {
    /// Whether this severity is [`Self::Error`].
    #[inline]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::Error)
    }

    /// Whether this severity is [`Self::Warning`].
    #[inline]
    pub const fn is_warning(self) -> bool {
        matches!(self, Self::Warning)
    }

    /// Stable lowercase wire/diagnostic name (`"error"` or `"warning"`).
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

impl fmt::Display for AccessibilitySeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Machine-readable rule identifier for an [`AccessibilityFinding`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum AccessibilityFindingCode {
    /// Multiple realized nodes share the same [`AutomationId`].
    DuplicateAutomationId,
    /// An enabled interactive control has no non-blank accessible name.
    UnnamedInteractiveControl,
    /// A visible dialog has no accessible name or heading.
    UnnamedDialog,
    /// A disabled node holds keyboard focus.
    FocusedDisabledNode,
    /// A focused node does not advertise [`SemanticAction::Focus`].
    FocusedUnfocusableNode,
    /// Multiple independent nodes report keyboard focus simultaneously.
    MultipleFocusedNodes,
    /// Keyboard focus sits behind an active visible modal dialog.
    FocusOutsideActiveModal,
    /// An active modal dialog contains focusable controls, but none holds focus.
    ModalWithoutFocus,
    /// A focused node has no visible cells outside a scrollable viewport.
    FocusedOutOfView,
    /// A read-only control advertises a value-mutating action.
    ReadOnlyWithEditableAction,
    /// A node's `in_view`, `covered`, or `actionable` flags contradict its bounds, state, or actions.
    ActionableStateMismatch,
    /// A node's `expanded` state contradicts its `Expand` / `Collapse` actions.
    ExpandCollapseMismatch,
    /// A node's [`SemanticRange`] has non-finite values, inverted bounds, non-positive step, or an out-of-bounds value.
    InvalidRange,
    /// A non-sensitive invalid control has neither a description nor a live error child.
    InvalidControlWithoutDescription,
    /// An enabled interactive leaf node uses [`SemanticRole::Generic`] instead of a specific control role.
    InteractiveGenericRole,
}

impl AccessibilityFindingCode {
    /// Stable snake_case identifier for CLI, JSON, and test matching.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DuplicateAutomationId => "duplicate_automation_id",
            Self::UnnamedInteractiveControl => "unnamed_interactive_control",
            Self::UnnamedDialog => "unnamed_dialog",
            Self::FocusedDisabledNode => "focused_disabled_node",
            Self::FocusedUnfocusableNode => "focused_unfocusable_node",
            Self::MultipleFocusedNodes => "multiple_focused_nodes",
            Self::FocusOutsideActiveModal => "focus_outside_active_modal",
            Self::ModalWithoutFocus => "modal_without_focus",
            Self::FocusedOutOfView => "focused_out_of_view",
            Self::ReadOnlyWithEditableAction => "read_only_with_editable_action",
            Self::ActionableStateMismatch => "actionable_state_mismatch",
            Self::ExpandCollapseMismatch => "expand_collapse_mismatch",
            Self::InvalidRange => "invalid_range",
            Self::InvalidControlWithoutDescription => "invalid_control_without_description",
            Self::InteractiveGenericRole => "interactive_generic_role",
        }
    }

    /// Default severity emitted for this rule.
    #[inline]
    pub const fn default_severity(self) -> AccessibilitySeverity {
        match self {
            Self::DuplicateAutomationId
            | Self::UnnamedInteractiveControl
            | Self::FocusedDisabledNode
            | Self::FocusedUnfocusableNode
            | Self::MultipleFocusedNodes
            | Self::FocusOutsideActiveModal
            | Self::FocusedOutOfView
            | Self::ReadOnlyWithEditableAction
            | Self::ActionableStateMismatch
            | Self::ExpandCollapseMismatch
            | Self::InvalidRange => AccessibilitySeverity::Error,
            Self::UnnamedDialog
            | Self::ModalWithoutFocus
            | Self::InvalidControlWithoutDescription
            | Self::InteractiveGenericRole => AccessibilitySeverity::Warning,
        }
    }
}

impl fmt::Display for AccessibilityFindingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Configuration for [`SemanticTree::audit_accessibility_with`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccessibilityAuditOptions {
    /// Minimum severity retained in the report. Defaults to [`AccessibilitySeverity::Warning`].
    pub min_severity: AccessibilitySeverity,
    /// Whether to run interactive-control checks on nodes behind an open modal dialog.
    ///
    /// Identity, focus, and semantic-contract checks always inspect the full tree.
    pub include_behind_modal: bool,
    /// Rule codes suppressed from the report.
    pub ignored_codes: BTreeSet<AccessibilityFindingCode>,
}

impl Default for AccessibilityAuditOptions {
    fn default() -> Self {
        Self {
            min_severity: AccessibilitySeverity::Warning,
            include_behind_modal: false,
            ignored_codes: BTreeSet::new(),
        }
    }
}

impl AccessibilityAuditOptions {
    /// Create default audit options (errors and warnings enabled, nodes behind modals skipped for
    /// ordinary interactive checks).
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep only findings at or above `severity`.
    pub fn min_severity(mut self, severity: AccessibilitySeverity) -> Self {
        self.min_severity = severity;
        self
    }

    /// Keep only [`AccessibilitySeverity::Error`] findings.
    pub fn errors_only(mut self) -> Self {
        self.min_severity = AccessibilitySeverity::Error;
        self
    }

    /// Include controls sitting behind an open modal dialog when checking interactive naming and
    /// roles.
    pub fn include_behind_modal(mut self, include: bool) -> Self {
        self.include_behind_modal = include;
        self
    }

    /// Suppress one finding code from the report.
    pub fn ignore_code(mut self, code: AccessibilityFindingCode) -> Self {
        self.ignored_codes.insert(code);
        self
    }

    /// Suppress multiple finding codes from the report.
    pub fn ignore_codes(
        mut self,
        codes: impl IntoIterator<Item = AccessibilityFindingCode>,
    ) -> Self {
        self.ignored_codes.extend(codes);
        self
    }

    fn allows(&self, code: AccessibilityFindingCode, severity: AccessibilitySeverity) -> bool {
        severity >= self.min_severity && !self.ignored_codes.contains(&code)
    }
}

/// Stable, redaction-safe reference to a node in an audited [`SemanticTree`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccessibilityNodeRef {
    /// Stable node identifier within the audited [`SemanticTree`] and across frames.
    pub id: SemanticNodeId,
    /// App-authored automation identity, when assigned.
    pub automation_id: Option<AutomationId>,
    /// Semantic role of the node.
    pub role: SemanticRole,
    /// Unclipped layout bounds in cell coordinates.
    pub bounds: Rect,
    /// Visible bounds after ancestor and viewport clipping.
    pub clipped_bounds: Rect,
}

impl AccessibilityNodeRef {
    fn from_node(node: &SemanticNode) -> Self {
        Self {
            id: node.id,
            automation_id: node.automation_id.clone(),
            role: node.role,
            bounds: node.bounds,
            clipped_bounds: node.clipped_bounds,
        }
    }
}

impl fmt::Display for AccessibilityNodeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", role_slug(self.role))?;
        if let Some(id) = &self.automation_id {
            write!(f, " #{id}")?;
        } else {
            write!(f, " [node:0x{:x}]", self.id.raw())?;
        }
        write!(
            f,
            " ({},{} {}x{})",
            self.bounds.x, self.bounds.y, self.bounds.w, self.bounds.h
        )
    }
}

/// One actionable finding produced by an accessibility audit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccessibilityFinding {
    /// Machine-readable rule identifier.
    pub code: AccessibilityFindingCode,
    /// Severity of this finding.
    pub severity: AccessibilitySeverity,
    /// Stable reference to the primary node that triggered the finding.
    pub node: AccessibilityNodeRef,
    /// Stable references to additional nodes involved in the finding (for example, nodes sharing a
    /// duplicate automation ID, competing focused nodes, or an active modal).
    pub related: Vec<AccessibilityNodeRef>,
    /// Redaction-safe explanation of the defect and recommended fix.
    pub message: String,
}

impl fmt::Display for AccessibilityFinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] {} {} - {}",
            self.severity, self.code, self.node, self.message
        )
    }
}

/// Result of auditing one [`SemanticTree`] for accessibility and semantic consistency.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccessibilityAuditReport {
    /// Session generation represented by the audited [`SemanticTree`].
    pub generation: u64,
    /// Viewport of the audited [`SemanticTree`].
    pub viewport: Rect,
    /// Findings sorted with errors first, then warnings, in deterministic rule and tree order.
    pub findings: Vec<AccessibilityFinding>,
}

impl AccessibilityAuditReport {
    /// Whether the audit produced no findings.
    #[inline]
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    /// Whether the audit produced at least one [`AccessibilitySeverity::Error`] finding.
    #[inline]
    pub fn has_errors(&self) -> bool {
        self.findings.iter().any(|f| f.severity.is_error())
    }

    /// Number of [`AccessibilitySeverity::Error`] findings.
    pub fn error_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity.is_error())
            .count()
    }

    /// Number of [`AccessibilitySeverity::Warning`] findings.
    pub fn warning_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity.is_warning())
            .count()
    }

    /// Iterate over [`AccessibilitySeverity::Error`] findings.
    pub fn errors(&self) -> impl Iterator<Item = &AccessibilityFinding> {
        self.findings.iter().filter(|f| f.severity.is_error())
    }

    /// Iterate over [`AccessibilitySeverity::Warning`] findings.
    pub fn warnings(&self) -> impl Iterator<Item = &AccessibilityFinding> {
        self.findings.iter().filter(|f| f.severity.is_warning())
    }

    /// Iterate over findings matching `code`.
    pub fn findings_for_code(
        &self,
        code: AccessibilityFindingCode,
    ) -> impl Iterator<Item = &AccessibilityFinding> {
        self.findings.iter().filter(move |f| f.code == code)
    }

    /// Iterate over findings whose primary or related target matches `id`.
    pub fn findings_for_node(
        &self,
        id: SemanticNodeId,
    ) -> impl Iterator<Item = &AccessibilityFinding> {
        self.findings
            .iter()
            .filter(move |f| f.node.id == id || f.related.iter().any(|rel| rel.id == id))
    }

    /// Iterate over findings whose primary or related target matches `id`.
    pub fn findings_for_automation_id<'a>(
        &'a self,
        id: &'a AutomationId,
    ) -> impl Iterator<Item = &'a AccessibilityFinding> {
        self.findings.iter().filter(move |f| {
            f.node.automation_id.as_ref() == Some(id)
                || f.related
                    .iter()
                    .any(|rel| rel.automation_id.as_ref() == Some(id))
        })
    }
}

impl fmt::Display for AccessibilityAuditReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.findings.is_empty() {
            return write!(
                f,
                "accessibility audit clean (generation {}, viewport {}x{})",
                self.generation, self.viewport.w, self.viewport.h
            );
        }
        writeln!(
            f,
            "accessibility audit found {} error(s), {} warning(s) (generation {}, viewport {}x{}):",
            self.error_count(),
            self.warning_count(),
            self.generation,
            self.viewport.w,
            self.viewport.h
        )?;
        for finding in &self.findings {
            writeln!(f, "  {finding}")?;
        }
        Ok(())
    }
}

impl SemanticTree {
    /// Run an opt-in accessibility and semantic consistency audit with default options.
    ///
    /// Findings never include sensitive node values, text content, descriptions, or names.
    pub fn audit_accessibility(&self) -> AccessibilityAuditReport {
        self.audit_accessibility_with(&AccessibilityAuditOptions::default())
    }

    /// Run an opt-in accessibility and semantic consistency audit with explicit `options`.
    ///
    /// Findings never include sensitive node values, text content, descriptions, or names.
    pub fn audit_accessibility_with(
        &self,
        options: &AccessibilityAuditOptions,
    ) -> AccessibilityAuditReport {
        let index = AuditTree::new(self);
        let mut findings = Vec::new();

        index.check_duplicate_automation_ids(&mut findings);
        index.check_focus_and_modals(&mut findings);
        index.check_contract_invariants(&mut findings);
        index.check_interactive_naming_and_roles(options, &mut findings);

        findings.retain(|finding| options.allows(finding.code, finding.severity));
        findings.sort_by_key(|finding| !finding.severity.is_error());

        AccessibilityAuditReport {
            generation: self.generation,
            viewport: self.viewport,
            findings,
        }
    }
}

struct Entry<'a> {
    node: &'a SemanticNode,
    parent: Option<usize>,
    /// True when this node sits inside an atomic or composite control (such as a `ComboBox`
    /// trigger) whose outer node represents the control to assistive technology.
    composite_internal: bool,
    /// True when this node or any ancestor is marked sensitive.
    sensitive: bool,
}

struct AuditTree<'a> {
    entries: Vec<Entry<'a>>,
    /// Overlay order and entry index of the topmost visible modal dialog.
    active_modal: Option<(u64, usize)>,
}

impl<'a> AuditTree<'a> {
    fn new(tree: &'a SemanticTree) -> Self {
        let mut entries = Vec::new();
        collect_entries(&tree.root, None, false, false, &mut entries);

        let active_modal = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.node.modal && entry.node.in_view)
            .filter_map(|(idx, entry)| entry.node.overlay_order.map(|order| (order, idx)))
            .max_by_key(|&(order, idx)| (order, idx));

        Self {
            entries,
            active_modal,
        }
    }

    fn ancestors(&self, idx: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.entries[idx].parent, |&cur| self.entries[cur].parent)
    }

    fn has_focused_ancestor(&self, idx: usize) -> bool {
        self.ancestors(idx)
            .any(|ancestor| self.entries[ancestor].node.focused)
    }

    fn has_terminal_ancestor(&self, idx: usize) -> bool {
        self.ancestors(idx)
            .any(|ancestor| self.entries[ancestor].node.role == SemanticRole::Terminal)
    }

    fn behind_active_modal(&self, node: &SemanticNode) -> bool {
        let Some((modal_order, _)) = self.active_modal else {
            return false;
        };
        node.overlay_order < Some(modal_order)
    }

    fn scrolled_out_of_viewport(&self, idx: usize) -> bool {
        let node = self.entries[idx].node;
        if node.bounds.is_empty() {
            return false;
        }
        for ancestor_idx in self.ancestors(idx) {
            let ancestor = self.entries[ancestor_idx].node;
            if ancestor.overlay_order != node.overlay_order
                || self.entries[ancestor_idx].parent.is_none()
            {
                break;
            }
            if ancestor.actions.contains(&SemanticAction::Scroll)
                || ancestor.role == SemanticRole::Generic
            {
                return true;
            }
            if ancestor.bounds.intersection(&node.bounds) != node.bounds {
                return false;
            }
        }
        false
    }

    fn check_duplicate_automation_ids(&self, findings: &mut Vec<AccessibilityFinding>) {
        let mut by_id: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (idx, entry) in self.entries.iter().enumerate() {
            if let Some(id) = entry.node.automation_id.as_ref() {
                by_id.entry(id.as_ref()).or_default().push(idx);
            }
        }

        let mut duplicates: Vec<Vec<usize>> = by_id
            .into_values()
            .filter(|indices| indices.len() > 1)
            .collect();
        duplicates.sort_by_key(|indices| indices[0]);

        for indices in duplicates {
            let primary = self.entries[indices[0]].node;
            let related = indices[1..]
                .iter()
                .map(|&idx| AccessibilityNodeRef::from_node(self.entries[idx].node))
                .collect();
            let count = indices.len();
            findings.push(finding(
                AccessibilityFindingCode::DuplicateAutomationId,
                primary,
                related,
                format!(
                    "{count} realized nodes share this automation ID; assign each control a unique automation ID."
                ),
            ));
        }
    }

    fn check_focus_and_modals(&self, findings: &mut Vec<AccessibilityFinding>) {
        let mut focus_roots = Vec::new();
        let mut focus_outside_modal = false;

        for (idx, entry) in self.entries.iter().enumerate() {
            let node = entry.node;
            if !node.focused {
                continue;
            }

            if !node.enabled {
                findings.push(finding(
                    AccessibilityFindingCode::FocusedDisabledNode,
                    node,
                    Vec::new(),
                    "Node reports keyboard focus while disabled; move focus to an enabled control."
                        .into(),
                ));
            }

            let ancestor_focused = self.has_focused_ancestor(idx);
            if !ancestor_focused {
                focus_roots.push(idx);

                if node.enabled
                    && !node.actions.contains(&SemanticAction::Focus)
                    && !self.has_terminal_ancestor(idx)
                {
                    findings.push(finding(
                        AccessibilityFindingCode::FocusedUnfocusableNode,
                        node,
                        Vec::new(),
                        "Node reports keyboard focus without advertising the Focus action.".into(),
                    ));
                }

                if !node.in_view && !self.scrolled_out_of_viewport(idx) {
                    findings.push(finding(
                        AccessibilityFindingCode::FocusedOutOfView,
                        node,
                        Vec::new(),
                        "Focused node has no visible cells outside a scrollable viewport; keep it visible or move focus."
                            .into(),
                    ));
                }

                if let Some((modal_order, modal_idx)) = self.active_modal
                    && node.overlay_order < Some(modal_order)
                {
                    focus_outside_modal = true;
                    findings.push(finding(
                        AccessibilityFindingCode::FocusOutsideActiveModal,
                        node,
                        vec![AccessibilityNodeRef::from_node(
                            self.entries[modal_idx].node,
                        )],
                        "Keyboard focus is behind an open modal dialog; move focus inside the active modal."
                            .into(),
                    ));
                }
            }
        }

        if focus_roots.len() > 1 {
            let primary = self.entries[focus_roots[0]].node;
            let related = focus_roots[1..]
                .iter()
                .map(|&idx| AccessibilityNodeRef::from_node(self.entries[idx].node))
                .collect();
            let count = focus_roots.len();
            findings.push(finding(
                AccessibilityFindingCode::MultipleFocusedNodes,
                primary,
                related,
                format!(
                    "{count} independent nodes report keyboard focus simultaneously; only one focus target may be active."
                ),
            ));
        }

        if let Some((modal_order, modal_idx)) = self.active_modal
            && !focus_outside_modal
        {
            let in_modal_layer = |entry: &&Entry<'a>| entry.node.overlay_order >= Some(modal_order);
            let has_focusable = self
                .entries
                .iter()
                .filter(in_modal_layer)
                .any(|e| e.node.enabled && e.node.actions.contains(&SemanticAction::Focus));
            let has_focused = self
                .entries
                .iter()
                .filter(in_modal_layer)
                .any(|e| e.node.focused);
            if has_focusable && !has_focused {
                findings.push(finding(
                    AccessibilityFindingCode::ModalWithoutFocus,
                    self.entries[modal_idx].node,
                    Vec::new(),
                    "Open modal dialog contains focusable controls, but none holds focus; request focus inside the modal."
                        .into(),
                ));
            }
        }
    }

    fn check_contract_invariants(&self, findings: &mut Vec<AccessibilityFinding>) {
        for (idx, entry) in self.entries.iter().enumerate() {
            // Skip the synthetic Application root for control-specific checks, while still
            // validating its actionable/in_view invariants.
            let node = entry.node;

            if let Some(reason) = actionable_mismatch_reason(node) {
                findings.push(finding(
                    AccessibilityFindingCode::ActionableStateMismatch,
                    node,
                    Vec::new(),
                    reason,
                ));
            }

            if idx == 0 {
                continue;
            }

            if node.enabled && node.read_only && has_mutating_action(&node.actions) {
                findings.push(finding(
                    AccessibilityFindingCode::ReadOnlyWithEditableAction,
                    node,
                    Vec::new(),
                    "Read-only node advertises a value-mutating action; omit SetValue, Toggle, Increment, and Decrement when read-only."
                        .into(),
                ));
            }

            if let Some(reason) = expand_collapse_mismatch_reason(node) {
                findings.push(finding(
                    AccessibilityFindingCode::ExpandCollapseMismatch,
                    node,
                    Vec::new(),
                    reason,
                ));
            }

            if let Some(range) = node.range
                && let Some(reason) = invalid_range_reason(range)
            {
                findings.push(finding(
                    AccessibilityFindingCode::InvalidRange,
                    node,
                    Vec::new(),
                    reason,
                ));
            }
        }
    }

    fn check_interactive_naming_and_roles(
        &self,
        options: &AccessibilityAuditOptions,
        findings: &mut Vec<AccessibilityFinding>,
    ) {
        for (idx, entry) in self.entries.iter().enumerate() {
            if idx == 0 {
                continue;
            }
            let node = entry.node;
            if !options.include_behind_modal && self.behind_active_modal(node) {
                continue;
            }

            if (node.role == SemanticRole::Dialog || node.modal)
                && node.in_view
                && !has_non_blank(node.name.as_deref())
                && !has_named_heading_descendant(node)
            {
                findings.push(finding(
                    AccessibilityFindingCode::UnnamedDialog,
                    node,
                    Vec::new(),
                    "Visible dialog has no accessible name; set a dialog title or .semantic_name(...)."
                        .into(),
                ));
            }

            if node.enabled
                && node.invalid
                && !entry.sensitive
                && !node.descendants().any(is_sensitive)
                && !has_non_blank(node.description.as_deref())
                && !has_live_error_descendant(node)
            {
                findings.push(finding(
                    AccessibilityFindingCode::InvalidControlWithoutDescription,
                    node,
                    Vec::new(),
                    "Invalid control has no error description; provide a description or live error message explaining what to fix."
                        .into(),
                ));
            }

            if !node.enabled || entry.composite_internal {
                continue;
            }

            if requires_accessible_name(node) && !has_effective_accessible_name(node) {
                findings.push(finding(
                    AccessibilityFindingCode::UnnamedInteractiveControl,
                    node,
                    Vec::new(),
                    "Enabled interactive control has no accessible name; add a label, placeholder, Field wrapper, or .semantic_name(...)."
                        .into(),
                ));
            }

            if node.role == SemanticRole::Generic
                && node.children.is_empty()
                && has_primary_interactive_action(&node.actions)
            {
                findings.push(finding(
                    AccessibilityFindingCode::InteractiveGenericRole,
                    node,
                    Vec::new(),
                    "Interactive leaf uses SemanticRole::Generic; assign an explicit control role with .semantic_role(...)."
                        .into(),
                ));
            }
        }
    }
}

fn collect_entries<'a>(
    node: &'a SemanticNode,
    parent: Option<usize>,
    composite_internal: bool,
    ancestor_sensitive: bool,
    entries: &mut Vec<Entry<'a>>,
) {
    let idx = entries.len();
    let sensitive = ancestor_sensitive || is_sensitive(node);
    entries.push(Entry {
        node,
        parent,
        composite_internal,
        sensitive,
    });
    let child_internal = composite_internal || is_composite_owner(node);
    for child in &node.children {
        collect_entries(child, Some(idx), child_internal, sensitive, entries);
    }
}

fn is_composite_owner(node: &SemanticNode) -> bool {
    matches!(
        node.role,
        SemanticRole::Button
            | SemanticRole::Link
            | SemanticRole::Checkbox
            | SemanticRole::Radio
            | SemanticRole::ComboBox
            | SemanticRole::Slider
            | SemanticRole::SpinButton
            | SemanticRole::TextBox
            | SemanticRole::TextArea
            | SemanticRole::HexArea
            | SemanticRole::Tab
            | SemanticRole::MenuItem
    ) || (node.role == SemanticRole::Group && node.value.is_some())
}

fn has_non_blank(text: Option<&str>) -> bool {
    text.is_some_and(|s| !s.trim().is_empty())
}

fn has_primary_interactive_action(actions: &[SemanticAction]) -> bool {
    actions.iter().any(|action| {
        matches!(
            action,
            SemanticAction::Click
                | SemanticAction::Focus
                | SemanticAction::SetValue
                | SemanticAction::Toggle
                | SemanticAction::Expand
                | SemanticAction::Collapse
                | SemanticAction::Increment
                | SemanticAction::Decrement
                | SemanticAction::SetTextSelection
        )
    })
}

fn has_mutating_action(actions: &[SemanticAction]) -> bool {
    actions.iter().any(|action| {
        matches!(
            action,
            SemanticAction::SetValue
                | SemanticAction::Toggle
                | SemanticAction::Increment
                | SemanticAction::Decrement
        )
    })
}

fn requires_accessible_name(node: &SemanticNode) -> bool {
    if !has_primary_interactive_action(&node.actions) {
        return false;
    }
    match node.role {
        SemanticRole::Button
        | SemanticRole::TextBox
        | SemanticRole::TextArea
        | SemanticRole::HexArea
        | SemanticRole::Checkbox
        | SemanticRole::Radio
        | SemanticRole::ComboBox
        | SemanticRole::Slider
        | SemanticRole::SpinButton
        | SemanticRole::Link
        | SemanticRole::Tab
        | SemanticRole::MenuItem
        | SemanticRole::ListItem
        | SemanticRole::TreeItem
        | SemanticRole::ProgressBar
        | SemanticRole::Separator
        | SemanticRole::Image => true,
        SemanticRole::Generic | SemanticRole::Group => node.children.is_empty(),
        _ => false,
    }
}

fn has_effective_accessible_name(node: &SemanticNode) -> bool {
    if has_non_blank(node.name.as_deref()) {
        return true;
    }
    // Composed list and tree rows may render their label in child Text nodes.
    if matches!(node.role, SemanticRole::ListItem | SemanticRole::TreeItem) {
        return has_named_non_sensitive_descendant(node);
    }
    false
}

fn has_named_non_sensitive_descendant(node: &SemanticNode) -> bool {
    node.children.iter().any(|child| {
        !is_sensitive(child)
            && (has_non_blank(child.name.as_deref()) || has_named_non_sensitive_descendant(child))
    })
}

fn has_named_heading_descendant(node: &SemanticNode) -> bool {
    node.descendants()
        .skip(1)
        .any(|child| child.role == SemanticRole::Heading && has_non_blank(child.name.as_deref()))
}

fn has_live_error_descendant(node: &SemanticNode) -> bool {
    node.descendants().skip(1).any(|child| {
        !is_sensitive(child)
            && child.live != SemanticLive::Off
            && has_non_blank(child.name.as_deref())
    })
}

fn actionable_mismatch_reason(node: &SemanticNode) -> Option<String> {
    let expected_in_view = node.clipped_bounds.w > 0 && node.clipped_bounds.h > 0;
    if node.in_view != expected_in_view {
        return Some(
            "Node in_view flag disagrees with whether clipped_bounds has positive area.".into(),
        );
    }
    if node.covered && (!node.enabled || !node.in_view || node.actions.is_empty()) {
        return Some(
            "Node reports covered=true while disabled, out of view, or listing no actions.".into(),
        );
    }
    let expected_actionable =
        node.enabled && node.in_view && !node.covered && !node.actions.is_empty();
    if node.actionable != expected_actionable {
        return Some(
            "Node actionable flag disagrees with (enabled && in_view && !covered && !actions.is_empty())."
                .into(),
        );
    }
    None
}

fn expand_collapse_mismatch_reason(node: &SemanticNode) -> Option<String> {
    let has_expand = node.actions.contains(&SemanticAction::Expand);
    let has_collapse = node.actions.contains(&SemanticAction::Collapse);
    if has_expand && has_collapse {
        return Some("Node advertises both Expand and Collapse actions simultaneously.".into());
    }
    match (node.expanded, has_expand, has_collapse) {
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

fn invalid_range_reason(range: SemanticRange) -> Option<String> {
    if [range.value, range.min, range.max, range.step]
        .into_iter()
        .flatten()
        .any(|number| !number.is_finite())
    {
        return Some("SemanticRange contains a non-finite number.".into());
    }
    if let (Some(min), Some(max)) = (range.min, range.max)
        && min > max
    {
        return Some("SemanticRange min exceeds max.".into());
    }
    if let Some(step) = range.step
        && step <= 0.0
    {
        return Some("SemanticRange step must be positive.".into());
    }
    if let Some(value) = range.value {
        if let Some(min) = range.min
            && value < min
        {
            return Some("SemanticRange value is below min.".into());
        }
        if let Some(max) = range.max
            && value > max
        {
            return Some("SemanticRange value exceeds max.".into());
        }
    }
    None
}

fn finding(
    code: AccessibilityFindingCode,
    node: &SemanticNode,
    related: Vec<AccessibilityNodeRef>,
    message: String,
) -> AccessibilityFinding {
    AccessibilityFinding {
        code,
        severity: code.default_severity(),
        node: AccessibilityNodeRef::from_node(node),
        related,
        message,
    }
}

fn role_slug(role: SemanticRole) -> &'static str {
    match role {
        SemanticRole::Application => "application",
        SemanticRole::Generic => "generic",
        SemanticRole::Text => "text",
        SemanticRole::Heading => "heading",
        SemanticRole::Button => "button",
        SemanticRole::TextBox => "text_box",
        SemanticRole::TextArea => "text_area",
        SemanticRole::HexArea => "hex_area",
        SemanticRole::Checkbox => "checkbox",
        SemanticRole::RadioGroup => "radio_group",
        SemanticRole::Radio => "radio",
        SemanticRole::ComboBox => "combo_box",
        SemanticRole::List => "list",
        SemanticRole::ListItem => "list_item",
        SemanticRole::Table => "table",
        SemanticRole::Row => "row",
        SemanticRole::ColumnHeader => "column_header",
        SemanticRole::Cell => "cell",
        SemanticRole::TabList => "tab_list",
        SemanticRole::Tab => "tab",
        SemanticRole::Tree => "tree",
        SemanticRole::TreeItem => "tree_item",
        SemanticRole::Dialog => "dialog",
        SemanticRole::Alert => "alert",
        SemanticRole::ProgressBar => "progress_bar",
        SemanticRole::Slider => "slider",
        SemanticRole::SpinButton => "spin_button",
        SemanticRole::ScrollView => "scroll_view",
        SemanticRole::Separator => "separator",
        SemanticRole::Status => "status",
        SemanticRole::Link => "link",
        SemanticRole::Terminal => "terminal",
        SemanticRole::Image => "image",
        SemanticRole::Menu => "menu",
        SemanticRole::MenuItem => "menu_item",
        SemanticRole::Toolbar => "toolbar",
        SemanticRole::Group => "group",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{SemanticValue, ValueSensitivity};

    fn make_node(id: u64, role: SemanticRole, bounds: Rect) -> SemanticNode {
        let in_view = bounds.w > 0 && bounds.h > 0;
        SemanticNode {
            table: None,
            id: SemanticNodeId::from_raw_for_test(id),
            automation_id: None,
            role,
            name: None,
            description: None,
            value: None,
            range: None,
            text: None,
            live: SemanticLive::Off,
            focused: false,
            enabled: true,
            read_only: false,
            invalid: false,
            busy: false,
            modal: false,
            selected: None,
            expanded: None,
            level: None,
            checked: None,
            bounds,
            clipped_bounds: bounds,
            in_view,
            covered: false,
            actionable: false,
            actions: Vec::new(),
            children: Vec::new(),
            overlay_order: None,
            runtime_node: None,
            pointer_node: None,
            opened: None,
            right_click_closes: false,
            name_is_borrowed: false,
        }
    }

    fn make_tree(children: Vec<SemanticNode>) -> SemanticTree {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let mut root = make_node(0, SemanticRole::Application, viewport);
        root.id = SemanticNodeId::ROOT;
        root.children = children;
        SemanticTree {
            generation: 1,
            viewport,
            root,
        }
    }

    fn interactive_button(id: u64, name: Option<&str>) -> SemanticNode {
        let mut btn = make_node(
            id,
            SemanticRole::Button,
            Rect {
                x: 0,
                y: 0,
                w: 10,
                h: 1,
            },
        );
        btn.name = name.map(str::to_owned);
        btn.actions = vec![SemanticAction::Click, SemanticAction::Focus];
        btn.actionable = true;
        btn
    }

    #[test]
    fn clean_tree_reports_no_findings() {
        let mut save = interactive_button(1, Some("Save"));
        save.automation_id = Some(AutomationId::new("save"));
        save.focused = true;
        let tree = make_tree(vec![save]);
        let report = tree.audit_accessibility();
        assert!(report.is_clean(), "{report}");
        assert!(!report.has_errors());
        assert_eq!(report.error_count(), 0);
        assert_eq!(report.warning_count(), 0);
    }

    #[test]
    fn detects_unnamed_controls_and_skips_composite_internals() {
        let unnamed = interactive_button(1, Some("   "));

        // ComboBox with a name owns an unnamed internal TextBox: no false positive.
        let mut combo = make_node(
            2,
            SemanticRole::ComboBox,
            Rect {
                x: 0,
                y: 2,
                w: 20,
                h: 1,
            },
        );
        combo.name = Some("Country".into());
        combo.expanded = Some(false);
        combo.actions = vec![
            SemanticAction::Click,
            SemanticAction::Focus,
            SemanticAction::Expand,
        ];
        combo.actionable = true;
        let mut inner_input = make_node(
            3,
            SemanticRole::TextBox,
            Rect {
                x: 0,
                y: 2,
                w: 18,
                h: 1,
            },
        );
        inner_input.actions = vec![SemanticAction::Focus, SemanticAction::SetValue];
        inner_input.actionable = true;
        combo.children.push(inner_input);

        let tree = make_tree(vec![unnamed, combo]);
        let report = tree.audit_accessibility();
        assert_eq!(report.findings.len(), 1, "{report}");
        assert_eq!(
            report.findings[0].code,
            AccessibilityFindingCode::UnnamedInteractiveControl
        );
        assert_eq!(report.findings[0].node.id.raw(), 1);
    }

    #[test]
    fn detects_focus_inconsistencies_and_modal_focus_violations() {
        // Focus behind an open modal + disabled focused node + multiple focused nodes.
        let mut behind = interactive_button(1, Some("Behind"));
        behind.focused = true;
        behind.enabled = false;
        behind.actionable = false;

        let mut modal_btn = interactive_button(3, Some("Confirm"));
        modal_btn.overlay_order = Some(1);
        modal_btn.focused = true;

        let mut dialog = make_node(
            2,
            SemanticRole::Dialog,
            Rect {
                x: 10,
                y: 4,
                w: 40,
                h: 10,
            },
        );
        dialog.modal = true;
        dialog.overlay_order = Some(1);
        dialog.children.push(modal_btn);

        let tree = make_tree(vec![behind, dialog]);
        let report = tree.audit_accessibility();

        let codes: Vec<_> = report.findings.iter().map(|f| f.code).collect();
        assert!(
            codes.contains(&AccessibilityFindingCode::FocusedDisabledNode),
            "{report}"
        );
        assert!(
            codes.contains(&AccessibilityFindingCode::FocusOutsideActiveModal),
            "{report}"
        );
        assert!(
            codes.contains(&AccessibilityFindingCode::MultipleFocusedNodes),
            "{report}"
        );
        assert!(
            codes.contains(&AccessibilityFindingCode::UnnamedDialog),
            "{report}"
        );
        // Errors are sorted before warnings.
        assert!(report.findings.first().unwrap().severity.is_error());
        assert!(report.findings.last().unwrap().severity.is_warning());
    }

    #[test]
    fn detects_action_state_range_and_read_only_inconsistencies() {
        let mut ro = make_node(
            1,
            SemanticRole::TextBox,
            Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 1,
            },
        );
        ro.name = Some("Code".into());
        ro.read_only = true;
        ro.actions = vec![SemanticAction::Focus, SemanticAction::SetValue];
        ro.actionable = true;

        let mut bad_expand = interactive_button(2, Some("Details"));
        bad_expand.expanded = Some(true);
        bad_expand.actions.push(SemanticAction::Expand);

        let mut bad_range = make_node(
            3,
            SemanticRole::Slider,
            Rect {
                x: 0,
                y: 2,
                w: 20,
                h: 1,
            },
        );
        bad_range.name = Some("Volume".into());
        bad_range.range = Some(SemanticRange {
            value: Some(150.0),
            min: Some(0.0),
            max: Some(100.0),
            step: Some(1.0),
        });
        bad_range.actions = vec![
            SemanticAction::Focus,
            SemanticAction::Increment,
            SemanticAction::Decrement,
        ];
        bad_range.actionable = true;

        let mut bad_actionable = interactive_button(4, Some("Broken"));
        bad_actionable.enabled = false;
        bad_actionable.actionable = true; // contradicts enabled=false

        let tree = make_tree(vec![ro, bad_expand, bad_range, bad_actionable]);
        let report = tree.audit_accessibility();

        let codes: Vec<_> = report.findings.iter().map(|f| f.code).collect();
        assert!(
            codes.contains(&AccessibilityFindingCode::ReadOnlyWithEditableAction),
            "{report}"
        );
        assert!(
            codes.contains(&AccessibilityFindingCode::ExpandCollapseMismatch),
            "{report}"
        );
        assert!(
            codes.contains(&AccessibilityFindingCode::InvalidRange),
            "{report}"
        );
        assert!(
            codes.contains(&AccessibilityFindingCode::ActionableStateMismatch),
            "{report}"
        );
    }

    #[test]
    fn never_leaks_sensitive_values_names_or_descriptions() {
        let mut secret = make_node(
            1,
            SemanticRole::TextBox,
            Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 1,
            },
        );
        secret.name = Some("hunter2-label".into());
        secret.description = Some("hunter2-desc".into());
        secret.value = Some(SemanticValue::redacted(ValueSensitivity::Sensitive));
        secret.invalid = true;
        secret.read_only = true;
        secret.actions = vec![SemanticAction::Focus, SemanticAction::SetValue];
        secret.actionable = true;

        let tree = make_tree(vec![secret]);
        let report = tree.audit_accessibility();

        // ReadOnlyWithEditableAction fires, InvalidControlWithoutDescription does NOT false-positive
        // on a sensitive control even if description were stripped.
        assert_eq!(
            report
                .findings_for_code(AccessibilityFindingCode::ReadOnlyWithEditableAction)
                .count(),
            1
        );
        assert_eq!(
            report
                .findings_for_code(AccessibilityFindingCode::InvalidControlWithoutDescription)
                .count(),
            0
        );

        let rendered = format!("{report}{report:?}");
        assert!(!rendered.contains("hunter2"), "leaked secret: {rendered}");
    }

    #[test]
    fn options_filter_severity_and_ignored_codes() {
        let mut dialog = make_node(
            1,
            SemanticRole::Dialog,
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 10,
            },
        );
        dialog.modal = true;
        let unnamed = interactive_button(2, None);

        let tree = make_tree(vec![dialog, unnamed]);

        let all = tree.audit_accessibility();
        assert_eq!(all.error_count(), 1);
        assert_eq!(all.warning_count(), 1);

        let errors_only =
            tree.audit_accessibility_with(&AccessibilityAuditOptions::new().errors_only());
        assert_eq!(errors_only.error_count(), 1);
        assert_eq!(errors_only.warning_count(), 0);

        let ignored = tree.audit_accessibility_with(
            &AccessibilityAuditOptions::new()
                .ignore_code(AccessibilityFindingCode::UnnamedInteractiveControl),
        );
        assert_eq!(ignored.error_count(), 0);
        assert_eq!(ignored.warning_count(), 1);
    }

    #[test]
    fn focused_projected_descendant_of_terminal_is_exempt_from_focus_action_check() {
        let mut projected_child = make_node(
            2,
            SemanticRole::TextBox,
            Rect {
                x: 2,
                y: 2,
                w: 30,
                h: 1,
            },
        );
        projected_child.name = Some("Search".into());
        projected_child.focused = true;
        projected_child.read_only = true;
        // Projected pane controls have no local actions; focus transfers from the Terminal host.
        projected_child.actions = Vec::new();
        projected_child.actionable = false;

        let mut terminal = make_node(
            1,
            SemanticRole::Terminal,
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );
        terminal.actions = vec![
            SemanticAction::Click,
            SemanticAction::Focus,
            SemanticAction::Scroll,
            SemanticAction::SetTextSelection,
        ];
        terminal.actionable = true;
        terminal.children.push(projected_child.clone());

        let terminal_tree = make_tree(vec![terminal]);
        let terminal_report = terminal_tree.audit_accessibility();
        assert!(terminal_report.is_clean(), "{terminal_report}");

        // Negative control: outside a Terminal ancestor, a focused node without Focus still fails.
        let mut group = make_node(
            3,
            SemanticRole::Group,
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );
        group.children.push(projected_child);

        let group_tree = make_tree(vec![group]);
        let group_report = group_tree.audit_accessibility();
        assert_eq!(
            group_report
                .findings_for_code(AccessibilityFindingCode::FocusedUnfocusableNode)
                .count(),
            1,
            "{group_report}"
        );
    }
}
