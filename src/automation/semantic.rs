mod charts;
mod diagrams;
#[cfg(feature = "native-pane")]
mod pane;
#[cfg(feature = "native-pane")]
pub(crate) use pane::PaneNode;

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::OnceLock;

use crate::core::element::FieldParts;
use crate::core::event::{KeyMods, MouseButton};
use crate::core::node::{Node, NodeId, NodeKind, NodeTree, OverlayClick, WidgetNode};
use crate::style::Rect;
use crate::widgets::TabEdge;
use crate::widgets::internal::TriggerSemantics;
use crate::widgets::item_ids::{identity_hash, repeated_identities};

use super::AutomationId;
mod table;
pub use table::SemanticTable;

/// Stable semantic role exposed to automation and accessibility-oriented tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum SemanticRole {
    /// Synthetic root of a semantic tree.
    Application,
    /// Structural node without a more specific role.
    Generic,
    /// Static text.
    Text,
    /// Heading or panel title.
    Heading,
    /// Push button.
    Button,
    /// Single-line text input.
    TextBox,
    /// Multi-line text editor.
    TextArea,
    /// Binary viewer or editor.
    HexArea,
    /// Checkbox.
    Checkbox,
    /// Group of radio options.
    RadioGroup,
    /// One radio option.
    Radio,
    /// Select or combo box.
    ComboBox,
    /// List.
    List,
    /// List row.
    ListItem,
    /// Table.
    Table,
    /// Table row.
    Row,
    /// Table column header cell.
    ColumnHeader,
    /// Table cell.
    Cell,
    /// Tab collection.
    TabList,
    /// Tab.
    Tab,
    /// Tree.
    Tree,
    /// Tree item.
    TreeItem,
    /// Modal dialog.
    Dialog,
    /// Alert or toast.
    Alert,
    /// Progress indicator.
    ProgressBar,
    /// Adjustable numeric value.
    Slider,
    /// Text field for a number that can also be stepped.
    SpinButton,
    /// Scrollable region.
    ScrollView,
    /// Separator.
    Separator,
    /// Status information.
    Status,
    /// Hyperlink.
    Link,
    /// Embedded terminal.
    Terminal,
    /// Image or image-like canvas.
    Image,
    /// Menu.
    Menu,
    /// Menu item.
    MenuItem,
    /// Toolbar.
    Toolbar,
    /// Named or unnamed group.
    Group,
}

/// Why a semantic value is, or is not, shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueSensitivity {
    /// The value may be emitted.
    Public,
    /// The app explicitly marked the value sensitive.
    Sensitive,
    /// The widget masks the value.
    Masked,
}

/// Redaction-safe representation of a widget value.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticValue {
    /// Public value text. This is `None` for sensitive and masked values.
    pub text: Option<String>,
    /// Sensitivity policy applied before this value entered the semantic tree.
    pub sensitivity: ValueSensitivity,
}

impl SemanticValue {
    pub(crate) fn public(value: impl Into<String>) -> Self {
        Self {
            text: Some(value.into()),
            sensitivity: ValueSensitivity::Public,
        }
    }

    pub(crate) fn redacted(sensitivity: ValueSensitivity) -> Self {
        Self {
            text: None,
            sensitivity,
        }
    }
}

/// Tri-state checked value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum SemanticChecked {
    /// Not checked.
    False,
    /// Checked.
    True,
    /// Mixed or indeterminate.
    Mixed,
}

/// Stable identifier for a node in a [`SemanticTree`].
///
/// IDs stay stable across frames for the same widget or item so accessibility bridges can publish
/// incremental tree updates and route actions back to the target node. A row, tab or cell keeps
/// its ID when it moves within its widget, and another item in its place has another ID. This
/// needs an [`ItemId`](crate::ItemId) from the application or an identity the widget knows. Other
/// items go by their position. IDs reveal nothing about the item and differ in each process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SemanticNodeId(u64);

impl SemanticNodeId {
    /// Synthetic application root ID.
    pub const ROOT: Self = Self(0);

    /// Set for an item without a node of its own, such as a list row, and for no other node.
    const ITEM: u64 = 1 << 63;
    /// Set for a node whose ID follows the item it draws. Node IDs do not reach this bit.
    const NODE_ITEM: u64 = 1 << 62;

    pub(crate) const fn is_item(self) -> bool {
        self.0 & Self::ITEM != 0
    }

    /// Opaque raw identifier value.
    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Live-region announcement politeness for assistive technologies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SemanticLive {
    /// Not a live region.
    #[default]
    Off,
    /// Announce updates at the next graceful pause (for example status bars).
    Polite,
    /// Announce updates immediately (for example alerts and toasts).
    Assertive,
}

/// Numeric state of an adjustable or progress control. Every number is finite.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct SemanticRange {
    /// Committed value, or `None` when the control is empty.
    pub value: Option<f64>,
    /// Lowest allowed value, or `None` without a lower limit.
    pub min: Option<f64>,
    /// Highest allowed value, or `None` without an upper limit.
    pub max: Option<f64>,
    /// Positive step increment, when discrete.
    pub step: Option<f64>,
}

impl SemanticRange {
    /// Infinite limits mean no limit. Limits that no value satisfies leave nothing to report or
    /// step between, so only the value remains.
    pub(crate) fn new(value: Option<f64>, min: f64, max: f64, step: Option<f64>) -> Self {
        let finite = |number: f64| number.is_finite().then_some(number);
        let value = value.and_then(finite);
        if min <= max {
            Self {
                value,
                min: finite(min),
                max: finite(max),
                step: step.and_then(finite).filter(|step| *step > 0.0),
            }
        } else {
            Self {
                value,
                min: None,
                max: None,
                step: None,
            }
        }
    }

    /// Bits that compare equal for both zeros.
    fn canonical_bits(&self) -> [Option<u64>; 4] {
        [self.value, self.min, self.max, self.step]
            .map(|number| number.map(|number| (number + 0.0).to_bits()))
    }
}

impl PartialEq for SemanticRange {
    fn eq(&self, other: &Self) -> bool {
        self.canonical_bits() == other.canonical_bits()
    }
}

impl Eq for SemanticRange {}

/// Character position inside [`SemanticText`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SemanticTextPosition {
    /// Zero-based index into [`SemanticText::lines`].
    pub line: usize,
    /// Zero-based Unicode scalar (`char`) index within that line (`0..=line.text.chars().count()`).
    pub character: usize,
}

/// One line of text inside [`SemanticText`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticTextLine {
    /// Line text without a trailing newline.
    pub text: String,
    /// Text painted beside the line in a custom gutter, such as the source line number and
    /// change sign of a diff. Set on the first visual row of a line.
    pub marker: Option<String>,
    /// Whether this line soft-wraps into the following line without a hard line break.
    pub soft_wrapped: bool,
    /// Bounding rectangle of this line in cell coordinates, when known.
    pub bounds: Option<Rect>,
}

/// Text content, caret, and selection exposed by an input, text area, or terminal pane.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticText {
    /// Lines in reading order. Always contains at least one entry.
    pub lines: Vec<SemanticTextLine>,
    /// Active caret or selection focus position, when present.
    pub caret: Option<SemanticTextPosition>,
    /// Selection anchor position. Equal to `caret` when there is only a caret.
    pub selection_anchor: Option<SemanticTextPosition>,
    /// Whether the text cannot be edited directly.
    pub read_only: bool,
    /// Whether the control holds multi-line text.
    pub multiline: bool,
    /// Whether the text is masked (such as a password field). When `true`, `lines` holds mask
    /// characters rather than the underlying secret.
    pub masked: bool,
}

impl SemanticText {
    /// Convert a `(line, character)` position to a flat Unicode scalar index counting `\n`
    /// separators between non-soft-wrapped lines.
    pub fn flat_char_offset(&self, pos: SemanticTextPosition) -> usize {
        let mut offset = 0usize;
        for (idx, line) in self.lines.iter().enumerate() {
            let line_chars = line.text.chars().count();
            if idx == pos.line {
                return offset.saturating_add(pos.character.min(line_chars));
            }
            offset = offset.saturating_add(line_chars);
            if !line.soft_wrapped {
                offset = offset.saturating_add(1);
            }
        }
        offset
    }

    /// Convert a flat Unicode scalar index (inverse of [`Self::flat_char_offset`]) back to a
    /// `(line, character)` position.
    pub fn position_for_flat_char_offset(&self, target: usize) -> SemanticTextPosition {
        let mut remaining = target;
        let last_idx = self.lines.len().saturating_sub(1);
        for (idx, line) in self.lines.iter().enumerate() {
            let line_chars = line.text.chars().count();
            if remaining <= line_chars || idx == last_idx {
                return SemanticTextPosition {
                    line: idx,
                    character: remaining.min(line_chars),
                };
            }
            remaining = remaining.saturating_sub(line_chars);
            if !line.soft_wrapped {
                remaining = remaining.saturating_sub(1);
            }
        }
        SemanticTextPosition {
            line: 0,
            character: 0,
        }
    }
}

/// Operation a semantic node accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SemanticAction {
    /// Activate or click.
    Click,
    /// Move keyboard focus here.
    Focus,
    /// Replace or edit its value.
    SetValue,
    /// Toggle a binary or tri-state control.
    Toggle,
    /// Scroll the control.
    Scroll,
    /// Begin or receive a drag-and-drop operation.
    Drag,
    /// Expand hidden content.
    Expand,
    /// Collapse shown content.
    Collapse,
    /// Increment a numeric value by one step.
    Increment,
    /// Decrement a numeric value by one step.
    Decrement,
    /// Move the text caret or set a text selection range.
    SetTextSelection,
}

/// One node in a committed semantic tree.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticNode {
    /// Logical table size and position for tables, rows, headers and cells.
    pub table: Option<Box<SemanticTable>>,
    /// Stable node identifier within this tree and across frames.
    pub id: SemanticNodeId,
    /// App-authored automation identity.
    pub automation_id: Option<AutomationId>,
    /// Stable semantic role.
    pub role: SemanticRole,
    /// Accessible name.
    pub name: Option<String>,
    /// Supplementary description (for example a validation error message).
    pub description: Option<String>,
    /// Redaction-safe value.
    pub value: Option<SemanticValue>,
    /// Value, limits and step of a slider, number input or progress indicator.
    pub range: Option<SemanticRange>,
    /// Text content, caret, and selection for inputs, text areas, and terminal panes.
    pub text: Option<SemanticText>,
    /// Live-region announcement politeness.
    pub live: SemanticLive,
    /// Whether this node has keyboard focus.
    pub focused: bool,
    /// Whether this node accepts interaction.
    pub enabled: bool,
    /// Whether this control is read-only.
    pub read_only: bool,
    /// Whether this control currently holds an invalid value.
    pub invalid: bool,
    /// Whether this control represents ongoing busy/loading activity.
    pub busy: bool,
    /// Whether this node is a modal dialog.
    pub modal: bool,
    /// Selection state where applicable.
    pub selected: Option<bool>,
    /// Expansion state where applicable.
    pub expanded: Option<bool>,
    /// 1-based hierarchical level (for tree items and headings).
    pub level: Option<usize>,
    /// Checked state where applicable.
    pub checked: Option<SemanticChecked>,
    /// Layout bounds before clipping.
    pub bounds: Rect,
    /// Bounds after ancestor and viewport clipping.
    pub clipped_bounds: Rect,
    /// Whether `clipped_bounds` has positive area.
    pub in_view: bool,
    /// Whether a click at the center of `clipped_bounds` goes to something else: what is drawn
    /// over the node, or an open popover or menu that a click elsewhere closes. Always `false` for
    /// a node that lists no actions, is disabled or is out of view, and where the click lands on the
    /// control that opened the popover, which closes it. The wheel, a hover and a drag can still
    /// reach a covered node.
    pub covered: bool,
    /// Whether the node is enabled, in view, not covered and lists an action.
    pub actionable: bool,
    /// Supported operations.
    pub actions: Vec<SemanticAction>,
    /// Child semantic nodes.
    pub children: Vec<SemanticNode>,
    /// Overlay stacking index, set on an overlay root and inherited by its whole subtree.
    ///
    /// `None` for application content. A higher index is stacked above a lower one, which is how
    /// a point selector picks the topmost node under a cell.
    pub overlay_order: Option<u64>,
    /// The node that takes the focus and the value, which is a control inside a group or picker
    /// that stands for it.
    pub(crate) runtime_node: Option<NodeId>,
    /// The node that `bounds` belong to, which is where the pointer goes.
    pub(crate) pointer_node: Option<NodeId>,
    /// The open popover that this control opened.
    pub(crate) opened: Option<NodeId>,
    /// Whether a right click closes the popup that a click here opens. For a left click `covered`
    /// says so.
    pub(crate) right_click_closes: bool,
    /// Whether `name` was taken from something inside the node, which has reasons of its own to
    /// stay private.
    pub(crate) name_is_borrowed: bool,
}

impl SemanticNode {
    /// Return all nodes in depth-first order, including this node.
    pub fn descendants(&self) -> SemanticIter<'_> {
        SemanticIter { stack: vec![self] }
    }

    /// Concatenate this node's accessible text for selector matching.
    pub fn searchable_text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(name) = &self.name {
            parts.push(name.as_str());
        }
        if let Some(value) = &self.value
            && let Some(text) = &value.text
        {
            parts.push(text.as_str());
        }
        parts.join(" ")
    }
}

/// Depth-first semantic-node iterator.
pub struct SemanticIter<'a> {
    stack: Vec<&'a SemanticNode>,
}

impl<'a> Iterator for SemanticIter<'a> {
    type Item = &'a SemanticNode;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        self.stack.extend(node.children.iter().rev());
        Some(node)
    }
}

/// Coherent semantic projection committed by one session generation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticTree {
    /// Session generation represented by this tree.
    pub generation: u64,
    /// Viewport used for layout and clipping.
    pub viewport: Rect,
    /// Synthetic application root.
    pub root: SemanticNode,
}

impl SemanticTree {
    /// Iterate over every realized semantic node. The synthetic root is omitted.
    pub fn nodes(&self) -> impl Iterator<Item = &SemanticNode> {
        self.root
            .children
            .iter()
            .flat_map(SemanticNode::descendants)
    }

    /// Find all nodes carrying `id`.
    pub fn by_id(&self, id: &AutomationId) -> Vec<&SemanticNode> {
        self.nodes()
            .filter(|node| node.automation_id.as_ref() == Some(id))
            .collect()
    }

    /// The place of `item` among its siblings.
    pub(crate) fn sibling_index(&self, item: SemanticNodeId) -> Option<usize> {
        self.nodes()
            .find_map(|node| node.children.iter().position(|child| child.id == item))
    }

    /// Find the node with stable [`SemanticNodeId`] `id`, including the synthetic root.
    pub fn node(&self, id: SemanticNodeId) -> Option<&SemanticNode> {
        if id == self.root.id {
            return Some(&self.root);
        }
        self.nodes().find(|node| node.id == id)
    }
}

fn alloc_unique_id(mut candidate: u64, used: &mut HashSet<u64>) -> SemanticNodeId {
    if candidate == SemanticNodeId::ROOT.raw() {
        candidate = 1;
    }
    while !used.insert(candidate) {
        candidate = candidate.wrapping_add(1);
        if candidate == SemanticNodeId::ROOT.raw() {
            candidate = 1;
        }
    }
    SemanticNodeId(candidate)
}

fn realized_semantic_id(id: NodeId) -> SemanticNodeId {
    SemanticNodeId(
        (((u64::from(id.generation) & 0x3FFF_FFFF) << 30) | u64::from(id.index & 0x3FFF_FFFF))
            .saturating_add(1),
    )
}

/// What a synthetic node stands for among its siblings: an item that has an identity, or else
/// whatever is at an index.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ItemKey {
    At(usize),
    Is(u64),
}

impl ItemKey {
    fn new(index: usize, identity: Option<u64>) -> Self {
        identity.map_or(Self::At(index), Self::Is)
    }
}

/// Identities of sibling items by their application IDs. An ID that repeats names none of them.
fn sibling_identities<'a>(
    ids: impl Iterator<Item = Option<&'a crate::ItemId>>,
) -> Vec<Option<u64>> {
    let mut identities: Vec<_> = ids.map(|id| id.map(identity_hash)).collect();
    let repeated = repeated_identities(identities.iter().copied().flatten());
    for identity in &mut identities {
        *identity = identity.filter(|id| !repeated.contains(id));
    }
    identities
}

/// An ID for an item that has no node of its own, stable while the item stays in `parent`.
fn synthetic_semantic_id(
    parent: NodeId,
    tag: u8,
    primary: ItemKey,
    secondary: ItemKey,
    used: &mut HashSet<u64>,
) -> SemanticNodeId {
    let hash = item_hash(parent, tag, primary, secondary);
    alloc_unique_id(hash | SemanticNodeId::ITEM, used)
}

fn item_hash(parent: NodeId, tag: u8, primary: ItemKey, secondary: ItemKey) -> u64 {
    // An item's identity can be private, such as an account number. The secret of this process
    // keeps anyone who sees the ID from confirming a guess.
    static SECRET: OnceLock<RandomState> = OnceLock::new();
    SECRET.get_or_init(RandomState::new).hash_one((
        parent.index,
        parent.generation,
        tag,
        primary,
        secondary,
    ))
}

/// The ID of a node that says which item it draws, or else of the node itself.
fn node_semantic_id(node: &Node, used: &mut HashSet<u64>) -> SemanticNodeId {
    let item = node.semantic_detail.as_deref().and_then(|d| d.item);
    let id = match (item, node.parent) {
        (Some(item), Some(parent)) => {
            let hash = item_hash(parent, NODE_ITEM, ItemKey::Is(item), ItemKey::At(0));
            (hash >> 2) | SemanticNodeId::NODE_ITEM
        }
        _ => realized_semantic_id(node.id).raw(),
    };
    alloc_unique_id(id, used)
}

pub(crate) fn project_semantic_tree(
    tree: &NodeTree,
    viewport: Rect,
    focused: Option<NodeId>,
    generation: u64,
    announcement: Option<&(String, SemanticLive)>,
) -> SemanticTree {
    project_table_semantics(tree, viewport, focused, generation, announcement, false)
}

pub(crate) fn project_table_semantics(
    tree: &NodeTree,
    viewport: Rect,
    focused: Option<NodeId>,
    generation: u64,
    announcement: Option<&(String, SemanticLive)>,
    windowed: bool,
) -> SemanticTree {
    tree.remembering_children(|| {
        project_tree(tree, viewport, focused, generation, announcement, windowed)
    })
}

fn project_tree(
    tree: &NodeTree,
    viewport: Rect,
    focused: Option<NodeId>,
    generation: u64,
    announcement: Option<&(String, SemanticLive)>,
    windowed: bool,
) -> SemanticTree {
    let mut seen = HashSet::new();
    let mut used_ids = HashSet::new();
    used_ids.insert(SemanticNodeId::ROOT.raw());
    // A hoisted portal leaves two nodes behind: an empty placeholder where the app declared it,
    // and the content it moved to an overlay root. The placeholder is where the widget author's
    // role, name, and automation ID sit, so both are skipped in the application pass and the
    // declaration is carried onto the root that actually has area and actions.
    let mut skipped: HashSet<NodeId> = tree.overlay_roots().iter().map(|root| root.id).collect();
    for overlay in tree.overlay_roots() {
        if let Some(placeholder) = hoisted_portal_placeholder(tree, overlay.id) {
            skipped.insert(placeholder);
        }
    }
    let mut children = Vec::new();
    if tree.is_valid(tree.root)
        && let Some(root) = project_node(
            tree,
            tree.root,
            viewport,
            viewport,
            focused,
            &skipped,
            &mut seen,
            &mut used_ids,
            windowed,
            None,
            false,
        )
    {
        children.push(root);
    }
    'overlays: for overlay in tree.overlay_roots() {
        // Hoisting removes the placeholder and its ancestors from the semantic path.
        // Keep their privacy flags even when the overlay supplies its own identity.
        let mut parent = tree.node(overlay.id).parent;
        let mut sensitive = false;
        while let Some(id) = parent.filter(|&id| tree.is_valid(id)) {
            let ancestor = tree.node(id);
            if ancestor.semantic_hidden {
                continue 'overlays;
            }
            sensitive |= ancestor.semantic_value_sensitive;
            parent = ancestor.parent;
        }
        if let Some(mut node) = project_node(
            tree,
            overlay.id,
            viewport,
            viewport,
            focused,
            &HashSet::new(),
            &mut seen,
            &mut used_ids,
            windowed,
            Some(overlay.order),
            sensitive,
        ) {
            if let Some(placeholder) = hoisted_portal_placeholder(tree, overlay.id) {
                inherit_portal_semantics(&mut node, tree.node(overlay.id), tree.node(placeholder));
            }
            if overlay.layer == crate::overlay::OverlayLayer::Toast && overlay.on_click.is_some() {
                // A restacking toast has a position-animation wrapper around its alert.
                let alert = if node.role == SemanticRole::Alert {
                    Some(&mut node)
                } else {
                    node.children
                        .iter_mut()
                        .find(|child| child.role == SemanticRole::Alert)
                };
                if let Some(alert) = alert {
                    alert.actions.push(SemanticAction::Click);
                    alert.actionable = alert.enabled && alert.in_view;
                }
            }
            if sensitive {
                node.value = Some(SemanticValue::redacted(ValueSensitivity::Sensitive));
                node.text = None;
            }
            children.push(node);
        }
    }
    name_picker_parts(tree, &mut children);
    let mut openers = Vec::new();
    find_openers(&children, &mut openers);
    mark_covered(tree, &openers, &mut children);
    if let Some((message, live)) = announcement {
        let id = synthetic_semantic_id(
            tree.root,
            SYNTHETIC_ANNOUNCEMENT,
            ItemKey::At(0),
            ItemKey::At(0),
            &mut used_ids,
        );
        let role = match live {
            SemanticLive::Assertive => SemanticRole::Alert,
            _ => SemanticRole::Status,
        };
        let mut node = synthetic_node(
            id,
            role,
            Some(message.clone()),
            None,
            Rect::default(),
            viewport,
            viewport,
            true,
            Vec::new(),
            tree.root,
            None,
            Vec::new(),
        );
        node.live = *live;
        node.runtime_node = None;
        node.pointer_node = None;
        children.push(node);
    }

    SemanticTree {
        generation,
        viewport,
        root: SemanticNode {
            table: None,
            id: SemanticNodeId::ROOT,
            automation_id: None,
            role: SemanticRole::Application,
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
            bounds: viewport,
            clipped_bounds: viewport,
            in_view: viewport.w > 0 && viewport.h > 0,
            covered: false,
            actionable: false,
            actions: Vec::new(),
            children,
            overlay_order: None,
            runtime_node: None,
            pointer_node: None,
            opened: None,
            right_click_closes: false,
            name_is_borrowed: false,
        },
    }
}

/// Collect each open popover with the node that opened it.
fn find_openers(nodes: &[SemanticNode], openers: &mut Vec<(NodeId, NodeId)>) {
    for node in nodes {
        openers.extend(node.opened.zip(node.pointer_node));
        find_openers(&node.children, openers);
    }
}

/// Withdraw `actionable` from every node whose click would go to something else.
fn mark_covered(tree: &NodeTree, openers: &[(NodeId, NodeId)], nodes: &mut [SemanticNode]) {
    for node in nodes {
        if node.enabled
            && node.in_view
            && let Some(id) = node.pointer_node
        {
            let (x, y) = click_point(node.clipped_bounds);
            let closes = |button| closes_own_popup(tree, openers, id, button, x, y);
            if node.actionable {
                node.covered = tree.is_covered_at(id, x, y) && !closes(MouseButton::Left);
                node.actionable = !node.covered;
            }
            node.right_click_closes = closes(MouseButton::Right);
        }
        mark_covered(tree, openers, &mut node.children);
    }
}

/// Whether a click at `(x, y)` in `id` closes the popup that a click there opens. That is what the
/// click is for, although the popup consumes it.
fn closes_own_popup(
    tree: &NodeTree,
    openers: &[(NodeId, NodeId)],
    id: NodeId,
    button: MouseButton,
    x: i16,
    y: i16,
) -> bool {
    let Some((overlay, OverlayClick::Dismiss)) = tree.overlay_click_at(button, x, y, KeyMods::NONE)
    else {
        return false;
    };
    let Some(popover) = tree.node(overlay.id).parent.filter(|id| tree.is_valid(*id)) else {
        return false;
    };
    let NodeKind::Popover(popup) = &tree.node(popover).kind else {
        return false;
    };
    if tree.overlay_consuming_click(id, button, x, y) != Some(overlay.id)
        || tree.is_drawn_over(id, button, x, y)
    {
        return false;
    }
    let opener = openers.iter().find(|(opened, _)| *opened == popover);
    let opener = opener.map(|(_, opener)| *opener);
    // A clickable region that holds nothing but the popover opens it as well, unless the click
    // missed the control inside that does.
    let missed = opener.is_some_and(|opener| !tree.node(opener).rect.contains(x, y));
    let around = |target| !missed && holds_only(tree, target, popover);
    if let Some(ClickLanding::Node(target)) = click_landing(tree, id, x, y) {
        let region = matches!(&tree.node(target).kind, NodeKind::MouseRegion(region) if region_takes_click(region));
        if opener.is_some_and(|opener| tree.is_descendant(opener, target))
            || region && around(target)
        {
            return true;
        }
    }
    button == MouseButton::Right
        && tree
            .context_menu_target(x, y)
            .is_some_and(|target| tree.is_descendant(*popup.trigger, target) || around(target))
}

/// Whether `outer` lays out `inner` and nothing beside it.
fn holds_only(tree: &NodeTree, outer: NodeId, inner: NodeId) -> bool {
    let mut around = tree.node(inner).parent;
    while let Some(id) = around.filter(|id| tree.is_valid(*id)) {
        if tree.node(id).children.len() != 1 {
            return false;
        }
        if id == outer {
            return true;
        }
        around = tree.node(id).parent;
    }
    false
}

/// The empty placeholder left behind when `root` is a portal's hoisted content.
///
/// Returns `None` for an overlay root that is not a portal's content, such as a popover or a
/// toast, and for an inline portal whose content was never hoisted.
fn hoisted_portal_placeholder(tree: &NodeTree, root: NodeId) -> Option<NodeId> {
    let parent = tree.node(root).parent?;
    if !tree.is_valid(parent) {
        return None;
    }
    match &tree.node(parent).kind {
        NodeKind::Portal(portal) if *portal.content == root => Some(parent),
        _ => None,
    }
}

/// Move a portal placeholder's declared identity onto the overlay root it hoisted.
///
/// Only identity is carried. State and actions belong to the realized content, which is what a
/// selector goes on to click or focus. A declaration on the content itself always wins.
fn inherit_portal_semantics(node: &mut SemanticNode, root: &Node, placeholder: &Node) {
    if root.semantic_role.is_none()
        && let Some(role) = placeholder.semantic_role
    {
        node.role = role;
        if role == SemanticRole::Dialog {
            node.modal = true;
        }
        if root.semantic_live.is_none() && placeholder.semantic_live.is_none() {
            node.live = default_live_for_role(role);
        }
    }
    if root.semantic_name.is_none()
        && let Some(name) = &placeholder.semantic_name
    {
        node.name = Some(name.to_string());
        node.name_is_borrowed = false;
    }
    if root.automation_id.is_none()
        && let Some(automation_id) = &placeholder.automation_id
    {
        node.automation_id = Some(automation_id.clone());
    }
    if root.semantic_live.is_none()
        && let Some(live) = placeholder.semantic_live
    {
        node.live = live;
    }
    if root.semantic_level.is_none()
        && let Some(level) = placeholder.semantic_level
    {
        node.level = Some(level);
    }
}

#[allow(clippy::too_many_arguments)]
fn project_node(
    tree: &NodeTree,
    id: NodeId,
    viewport: Rect,
    ancestor_clip: Rect,
    focused: Option<NodeId>,
    skipped_overlay_roots: &HashSet<NodeId>,
    seen: &mut HashSet<NodeId>,
    used_ids: &mut HashSet<u64>,
    windowed: bool,
    overlay_order: Option<u64>,
    sensitive: bool,
) -> Option<SemanticNode> {
    if !tree.is_valid(id) || !seen.insert(id) {
        return None;
    }
    let node = tree.node(id);
    // An inert subtree takes no more input. It is only finishing its exit animation.
    if node.semantic_hidden || node.inert {
        return None;
    }
    // Whether this node or anything around it is marked sensitive.
    let sensitive = sensitive || node.semantic_value_sensitive;
    let semantic_id = node_semantic_id(node, used_ids);
    let clipped_bounds = node
        .rect
        .intersection(&ancestor_clip)
        .intersection(&viewport);
    let mut actions = semantic_actions(node);
    let enabled = !node.kind.is_disabled()
        && match &node.kind {
            NodeKind::MouseRegion(region) => region.enabled,
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(terminal) => terminal.scale == 1.0,
            NodeKind::Popover(popup) if node.semantic_role == Some(SemanticRole::ComboBox) => {
                !tree.node(*popup.trigger).kind.is_disabled()
            }
            _ => true,
        };
    // Scripted clicks target the centre of the clipped bounds. Gutters,
    // gaps and the unfilled part of the final row cannot move a byte cursor.
    if let NodeKind::HexArea(hex) = &node.kind
        && hex.on_cursor_change.is_some()
    {
        let (x, y) = click_point(clipped_bounds);
        if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y))
            && hex.pointer_hit(node.rect, x, y).is_some()
        {
            actions.push(SemanticAction::Click);
        }
    }
    let mut children = project_children(
        tree,
        node,
        viewport,
        clipped_bounds,
        focused,
        skipped_overlay_roots,
        seen,
        used_ids,
        windowed,
        overlay_order,
        sensitive,
    );
    if let NodeKind::Popover(popup) = &node.kind
        && !tree.node(*popup.trigger).semantic_hidden
        && let Some(trigger) = children.first_mut()
    {
        describe_trigger(tree, node, popup, trigger, sensitive);
    }
    let mut items = synthetic_semantic_children(
        tree,
        windowed,
        node,
        clipped_bounds,
        viewport,
        enabled,
        overlay_order,
        used_ids,
    );
    if sensitive {
        items.iter_mut().for_each(redact_values);
    }
    children.extend(items);
    if let NodeKind::Input(input) = &node.kind
        && !sensitive
    {
        children.extend(input_error(
            node,
            input,
            clipped_bounds,
            viewport,
            overlay_order,
            used_ids,
        ));
    }
    let role = node.semantic_role.unwrap_or_else(|| role_for_node(node));
    let detail = node.semantic_detail.as_deref();
    let own_name = node
        .semantic_name
        .as_ref()
        .or_else(|| detail?.name.as_ref())
        .map(ToString::to_string)
        .or_else(|| name_for_node(node));
    let borrowed_name = || {
        let takes_part = match &node.kind {
            NodeKind::DragSource(source) => source.keyboard_dragging,
            NodeKind::DropTarget(target) => target.keyboard_insertion.is_some(),
            _ => false,
        };
        // "Picked up" and "Insert before" are read out on their own, so say what of. At rest the
        // content speaks for itself, and a second node with its name would only make selectors
        // ambiguous.
        takes_part.then(|| first_name(&children)).flatten()
    };
    let borrowed_name = own_name.is_none().then(borrowed_name).flatten();
    let name_is_borrowed = borrowed_name.is_some();
    let name = own_name.or(borrowed_name);
    let description = detail
        .and_then(|detail| detail.description.as_deref())
        .map(str::to_owned)
        .or_else(|| description_for_node(node, sensitive));
    let (value, text, range) = if sensitive {
        let value =
            value_for_node(node).map(|_| SemanticValue::redacted(ValueSensitivity::Sensitive));
        (value, None, None)
    } else {
        (
            value_for_node(node),
            text_for_node(node),
            range_for_node(tree, node),
        )
    };
    let live = node.semantic_live.unwrap_or_else(|| match &node.kind {
        NodeKind::Splitter(_) if focused == Some(id) => SemanticLive::Polite,
        NodeKind::DropTarget(target) if target.keyboard_insertion.is_some() => SemanticLive::Polite,
        kind if focused == Some(id) && diagrams::interactive(kind) => SemanticLive::Polite,
        _ => default_live_for_role(role),
    });
    let read_only = is_read_only_node(node);
    let invalid = detail.is_some_and(|detail| detail.invalid) || is_invalid_node(node);
    let busy = matches!(node.kind, NodeKind::Spinner(_));
    let modal = role == SemanticRole::Dialog;
    let (derived_selected, derived_expanded, checked) = states_for_node(node);
    let selected = node.semantic_selected.or(derived_selected);
    let expanded = node.semantic_expanded.or(derived_expanded);
    let runtime_node = resolve_semantic_actions(
        tree,
        node,
        clipped_bounds,
        expanded,
        &children,
        &mut actions,
    );
    if (click_depends_on_point(node) && click_has_effect(tree, id, clipped_bounds))
        || click_reaches_only_child(tree, id, &actions, clipped_bounds, &children)
    {
        actions.push(SemanticAction::Click);
    }
    if matches!(node.kind, NodeKind::PanView(_)) && wheel_pans(tree, id) {
        actions.push(SemanticAction::Scroll);
    }
    if role == SemanticRole::ComboBox
        && let NodeKind::Popover(popup) = &node.kind
        && popup.trigger_semantics == TriggerSemantics::Picker
    {
        speak_for_trigger(popup, &mut children, &mut actions);
    }
    actions.sort_by_key(|action| *action as u8);
    actions.dedup();
    let in_view = clipped_bounds.w > 0 && clipped_bounds.h > 0;
    let actionable = enabled && in_view && !actions.is_empty();

    let opened =
        expanded == Some(true) && matches!(&node.kind, NodeKind::Popover(popup) if popup.open);
    let mut projected = SemanticNode {
        table: match &node.kind {
            NodeKind::Table(t) => Some(Box::new(SemanticTable::for_table(t))),
            _ => None,
        },
        id: semantic_id,
        automation_id: node.automation_id.clone(),
        role,
        name,
        description,
        value,
        range,
        text,
        live,
        focused: focused == Some(id)
            || (role == SemanticRole::ComboBox && focused.is_some() && focused == runtime_node),
        enabled,
        read_only,
        invalid,
        busy,
        modal,
        selected,
        expanded,
        level: node.semantic_level,
        checked,
        bounds: node.rect,
        clipped_bounds,
        in_view,
        covered: false,
        actionable,
        actions,
        children,
        overlay_order,
        runtime_node,
        pointer_node: Some(id),
        opened: opened.then_some(id),
        right_click_closes: false,
        name_is_borrowed,
    };
    label_wrapped_control(tree, node, &mut projected);
    if let Some(parts) = detail.and_then(|detail| detail.field) {
        relate_field_parts(tree, node, parts, &mut projected, sensitive);
    }
    // Added last, so a tab strip never changes how the content around it is named.
    if let Some((tabs, edge)) = border_tabs(node, clipped_bounds, viewport, overlay_order, used_ids)
    {
        let index = match edge {
            TabEdge::Top => 0,
            TabEdge::Bottom => projected.children.len(),
        };
        projected.children.insert(index, tabs);
    }
    Some(projected)
}

/// The first name in reading order, passing over sensitive content. Never a value, which may be
/// private.
fn first_name(nodes: &[SemanticNode]) -> Option<String> {
    nodes
        .iter()
        .filter(|node| !is_sensitive(node))
        .find_map(|node| node.name.clone().or_else(|| first_name(&node.children)))
}

/// The tab strip a `VStack` or `Frame` draws in its border.
fn border_tabs(
    node: &Node,
    clip: Rect,
    viewport: Rect,
    overlay_order: Option<u64>,
    used_ids: &mut HashSet<u64>,
) -> Option<(SemanticNode, TabEdge)> {
    let (strip, tabs, name, titles, active, clickable, edge) = match &node.kind {
        NodeKind::VStack(stack) => {
            let (strip, tabs) = stack.border_tabs(node.rect)?;
            (
                strip,
                tabs,
                stack.title_prefix.as_deref().map(str::trim),
                &stack.tab_titles,
                stack.active_tab,
                stack.on_tab_change.is_some(),
                TabEdge::Top,
            )
        }
        NodeKind::Frame(frame) => {
            let (strip, tabs) = crate::widgets::internal::frame_border_tabs(frame, node.rect)?;
            (
                strip,
                tabs,
                None,
                &frame.tab_titles,
                frame.active_tab,
                frame.on_tab_change.is_some(),
                frame.tab_edge,
            )
        }
        _ => return None,
    };
    let active = active.min(titles.len().saturating_sub(1));
    let children = titles
        .iter()
        .zip(tabs)
        .enumerate()
        .map(|(index, (title, bounds))| {
            let id = synthetic_semantic_id(
                node.id,
                SYNTHETIC_TAB,
                ItemKey::At(index),
                ItemKey::At(0),
                used_ids,
            );
            let mut tab = synthetic_node(
                id,
                SemanticRole::Tab,
                Some(title.plain_content().trim().to_owned()),
                Some(index == active),
                bounds,
                clip,
                viewport,
                true,
                Vec::new(),
                node.id,
                overlay_order,
                Vec::new(),
            );
            // A tab cut off by the border, a label or the viewport may leave nothing to click.
            let (x, y) = click_point(tab.clipped_bounds);
            if clickable
                && tab.in_view
                && crate::app::input::mouse::border_tab_at(node, x, y) == Some(index)
            {
                tab.actions.push(SemanticAction::Click);
                tab.actionable = true;
            }
            tab
        })
        .collect();
    let id = synthetic_semantic_id(
        node.id,
        SYNTHETIC_BORDER_TABS,
        ItemKey::At(0),
        ItemKey::At(0),
        used_ids,
    );
    let name = name.filter(|name| !name.is_empty()).map(str::to_owned);
    let list = synthetic_node(
        id,
        // Not a `TabList`, which scripts take to mean the one `Tabs` widget on screen.
        SemanticRole::Group,
        name,
        None,
        strip,
        clip,
        viewport,
        true,
        Vec::new(),
        node.id,
        overlay_order,
        children,
    );
    Some((list, edge))
}

/// The error an input paints in its own row, as a live text.
fn input_error(
    node: &Node,
    input: &crate::widgets::internal::InputNode,
    clip: Rect,
    viewport: Rect,
    overlay_order: Option<u64>,
    used_ids: &mut HashSet<u64>,
) -> Option<SemanticNode> {
    let message = input.error.as_deref().filter(|text| !text.is_empty())?;
    let row = input.geometry(node.rect).error_row;
    let mut text = synthetic_node(
        synthetic_semantic_id(
            node.id,
            SYNTHETIC_INPUT_ERROR,
            ItemKey::At(0),
            ItemKey::At(0),
            used_ids,
        ),
        SemanticRole::Text,
        Some(message.to_owned()),
        None,
        // Without room for the row nothing is painted.
        row.unwrap_or(Rect { h: 0, ..node.rect }),
        clip,
        viewport,
        true,
        Vec::new(),
        node.id,
        overlay_order,
        Vec::new(),
    );
    text.live = SemanticLive::Polite;
    Some(text)
}

/// Settle what a form field says once its control is projected, since the control can sit inside a
/// memo, theme or component that the field cannot look into.
fn relate_field_parts(
    tree: &NodeTree,
    field: &Node,
    parts: FieldParts,
    node: &mut SemanticNode,
    sensitive: bool,
) {
    let position = |node: &SemanticNode, part: usize| {
        let id = realized_semantic_id(*field.children.get(part)?);
        node.children.iter().position(|child| child.id == id)
    };
    let control = position(node, parts.control);
    if field.semantic_name.is_none()
        && let Some(control) = control
        && one_control_named(tree, &node.children[control], node.name.as_deref())
    {
        node.name = None;
    }
    let Some(error) = parts.error.and_then(|part| position(node, part)) else {
        return;
    };
    let runtime = field.children.get(parts.control);
    if sensitive || runtime.is_some_and(|id| holds_sensitive(tree, *id)) {
        // The error can quote the value. It stays in the control's description, which snapshots
        // withhold.
        node.children.remove(error);
    } else if let Some(control) = control {
        // An input inside the control may announce the same text itself.
        let message = node.children[error].name.clone();
        let announced = node.children[control]
            .descendants()
            .any(|part| part.live != SemanticLive::Off && part.name == message);
        if announced {
            node.children[error].live = SemanticLive::Off;
        }
    }
}

/// Whether a node is, or only lays out, one control with this name. A group of several controls,
/// such as a date picker, is not one.
fn one_control_named(tree: &NodeTree, mut node: &SemanticNode, name: Option<&str>) -> bool {
    while wraps_one_control(tree, node) {
        node = &node.children[0];
    }
    let groups = matches!(
        node.role,
        SemanticRole::Group | SemanticRole::RadioGroup | SemanticRole::Generic
    );
    // A group can stand in for a control inside it, which does not make it one.
    let own = |id: &NodeId| tree.is_valid(*id) && realized_semantic_id(*id) == node.id;
    let runtime = node.runtime_node.filter(own);
    let interactive = runtime.is_some_and(|id| {
        let node = tree.node(id);
        node.is_focusable() || node.has_on_click()
    });
    node.name.as_deref() == name && (!groups || interactive)
}

/// Whether a node or anything inside it is marked sensitive, shown to readers or not.
fn holds_sensitive(tree: &NodeTree, id: NodeId) -> bool {
    tree.is_valid(id) && {
        let node = tree.node(id);
        node.semantic_value_sensitive
            || node
                .children
                .iter()
                .any(|child| holds_sensitive(tree, *child))
    }
}

#[allow(clippy::too_many_arguments)]
fn project_children(
    tree: &NodeTree,
    node: &Node,
    viewport: Rect,
    clipped_bounds: Rect,
    focused: Option<NodeId>,
    skipped_overlay_roots: &HashSet<NodeId>,
    seen: &mut HashSet<NodeId>,
    used_ids: &mut HashSet<u64>,
    windowed: bool,
    overlay_order: Option<u64>,
    sensitive: bool,
) -> Vec<SemanticNode> {
    node.children
        .iter()
        .filter(|child| !skipped_overlay_roots.contains(child))
        .filter_map(|child| {
            project_node(
                tree,
                *child,
                viewport,
                clipped_bounds,
                focused,
                skipped_overlay_roots,
                seen,
                used_ids,
                windowed,
                overlay_order,
                sensitive,
            )
        })
        .collect()
}

/// Withhold the content of the rows and cells of a sensitive widget.
fn redact_values(node: &mut SemanticNode) {
    if let Some(value) = &mut node.value {
        *value = SemanticValue::redacted(ValueSensitivity::Sensitive);
    }
    node.text = None;
    node.children.iter_mut().for_each(redact_values);
}

/// Put what an overlay says about its trigger on the control inside it.
fn describe_trigger(
    tree: &NodeTree,
    node: &Node,
    popup: &crate::widgets::internal::PopoverNode,
    trigger: &mut SemanticNode,
    mut sensitive: bool,
) {
    let mut control = trigger;
    while wraps_one_control(tree, control) {
        sensitive |= is_sensitive(control);
        control = &mut control.children[0];
    }
    sensitive |= is_sensitive(control);
    let Some(owner) = control.pointer_node.filter(|id| tree.is_valid(*id)) else {
        return;
    };
    match popup.trigger_semantics {
        TriggerSemantics::Expands => {
            if node.semantic_expanded.is_some() {
                return;
            }
            if control.expanded.is_none() && opens_popups(tree, control) {
                control.expanded = Some(popup.open);
            }
            if !popup.open {
                return;
            }
            if control.expanded == Some(true) {
                control.opened = Some(node.id);
                return;
            }
            // A label beside the only button does not make it another one. What reports a state of
            // its own, such as a section header, opens something else.
            let mut inputs = Vec::new();
            outermost_inputs(tree, control, &mut inputs);
            if let [only] = &mut inputs[..]
                && only.expanded.is_none()
                && opens_popups(tree, only)
            {
                only.opened = Some(node.id);
            }
        }
        TriggerSemantics::Describes => {
            let Some(text) = popup.description.as_deref() else {
                return;
            };
            let empty = control.children.is_empty()
                && control.role == SemanticRole::Group
                && control.name.is_none()
                && !takes_input(tree.node(owner));
            if sensitive || empty || control.name.as_deref() == Some(text) {
                return;
            }
            // An error or the tooltip of a nested control comes first.
            control.description = Some(match control.description.take() {
                Some(own) => join_descriptions(&own, Some(text)),
                None => text.to_owned(),
            });
        }
        TriggerSemantics::Picker | TriggerSemantics::Unrelated => {}
    }
}

/// Whether a popup on a control is what it opens. A list, table or text field has its own use, so a
/// popup beside it, such as a context menu or cell editor, is something else.
fn opens_popups(tree: &NodeTree, control: &SemanticNode) -> bool {
    match control.role {
        SemanticRole::Button | SemanticRole::Link => true,
        // A frame that opens a menu from its title does so whatever its centre does.
        SemanticRole::Group | SemanticRole::Generic | SemanticRole::Text => control
            .pointer_node
            .is_some_and(|id| tree.is_valid(id) && tree.node(id).has_on_click()),
        _ => false,
    }
}

/// Collect what takes input in `node`, without what is inside those controls.
fn outermost_inputs<'a>(
    tree: &NodeTree,
    node: &'a mut SemanticNode,
    inputs: &mut Vec<&'a mut SemanticNode>,
) {
    let own = node.pointer_node.filter(|id| tree.is_valid(*id));
    if own.is_some_and(|id| takes_input(tree.node(id))) {
        inputs.push(node);
        return;
    }
    for child in &mut node.children {
        outermost_inputs(tree, child, inputs);
    }
}

/// Keep the trigger of a picker from repeating the picker's name and value. A button says nothing
/// else, so the picker takes its actions and leaves it out. A text field stays for the query and
/// drops its placeholder or committed label, so that [`name_picker_parts`] can name it.
fn speak_for_trigger(
    popup: &crate::widgets::internal::PopoverNode,
    children: &mut Vec<SemanticNode>,
    actions: &mut Vec<SemanticAction>,
) {
    let Some(trigger) = children
        .first_mut()
        .filter(|child| child.runtime_node == Some(*popup.trigger))
    else {
        return;
    };
    if trigger.role == SemanticRole::Button {
        actions.append(&mut trigger.actions);
        children.remove(0);
    } else {
        trigger.name = None;
    }
}

/// Name the query field and popup list of each picker after the picker, unless the list has a
/// title. The field takes focus, so it needs a name of its own. A field label only reaches the
/// picker once everything around it is projected, and the list is usually in an overlay root, so
/// this runs over the finished tree.
fn name_picker_parts(tree: &NodeTree, nodes: &mut [SemanticNode]) {
    for runtime in tree.iter_with_overlays() {
        let NodeKind::Popover(popup) = &runtime.kind else {
            continue;
        };
        if popup.trigger_semantics != TriggerSemantics::Picker || !tree.is_valid(*popup.content) {
            continue;
        }
        let picker = realized_semantic_id(runtime.id);
        let content = realized_semantic_id(*popup.content);
        let Some(picker) = find_node(nodes, &|node| node.id == picker) else {
            continue;
        };
        let Some(name) = picker.name.clone() else {
            continue;
        };
        if let Some(query) = picker.children.first_mut()
            && query.role == SemanticRole::TextBox
        {
            query.name.get_or_insert_with(|| name.clone());
        }
        if let Some(content) = find_node(nodes, &|node| node.id == content)
            && let Some(list) = find_node(std::slice::from_mut(content), &|node| {
                node.role == SemanticRole::List
            })
        {
            list.name.get_or_insert(name);
        }
    }
}

fn find_node<'a>(
    nodes: &'a mut [SemanticNode],
    matches: &impl Fn(&SemanticNode) -> bool,
) -> Option<&'a mut SemanticNode> {
    nodes.iter_mut().find_map(|node| {
        if matches(node) {
            return Some(node);
        }
        find_node(&mut node.children, matches)
    })
}

/// Whether a node is marked sensitive, which always leaves a redacted value on it.
pub(super) fn is_sensitive(node: &SemanticNode) -> bool {
    node.value
        .as_ref()
        .is_some_and(|value| value.sensitivity == ValueSensitivity::Sensitive)
}

/// Move a label and error declared on a wrapper to the one control inside it, which is what takes
/// focus and gets announced. A wrapper around several controls keeps them as a group.
fn label_wrapped_control(tree: &NodeTree, wrapper: &Node, node: &mut SemanticNode) {
    let Some(detail) = wrapper.semantic_detail.as_deref() else {
        return;
    };
    if detail.value.is_some()
        || wrapper.semantic_role.is_some()
        || node.role != SemanticRole::Group
        || !holds_one_child(tree, wrapper, node)
        || takes_input(wrapper)
    {
        return;
    }
    let mut control = &mut node.children[0];
    while wraps_one_control(tree, control) {
        control = &mut control.children[0];
    }
    let Some(owner) = control.runtime_node.filter(|id| tree.is_valid(*id)) else {
        return;
    };
    let owner = tree.node(owner);
    if control.enabled && !owner.is_focusable() && control.role != SemanticRole::ComboBox {
        return;
    }
    if wrapper.semantic_name.is_none()
        && let Some(name) = &detail.name
    {
        node.name = None;
        // A combo box is run by its trigger, but the app names the combo box.
        let picker = owner
            .parent
            .filter(|id| tree.is_valid(*id))
            .map(|id| tree.node(id))
            .filter(|parent| parent.semantic_role == Some(SemanticRole::ComboBox));
        if picker.unwrap_or(owner).semantic_name.is_none() {
            control.name = Some(name.to_string());
            control.name_is_borrowed = false;
        }
    }
    if let Some(text) = &detail.description {
        node.description = None;
        let own = control.description.as_deref();
        let own = own.filter(|own| *own != text.as_ref());
        control.description = Some(join_descriptions(text, own));
    }
    control.invalid |= detail.invalid;
    node.invalid = false;
}

fn join_descriptions(first: &str, second: Option<&str>) -> String {
    match second {
        Some(second) if first.ends_with(['.', '!', '?']) => format!("{first} {second}"),
        Some(second) => format!("{first}. {second}"),
        None => first.to_owned(),
    }
}

fn takes_input(node: &Node) -> bool {
    node.is_focusable()
        || supports_semantic_click(node)
        || matches!(&node.kind, NodeKind::MouseRegion(region) if region_takes_click(region))
}

/// Whether the first child is the only one a node lays out. The other child of a popover is the
/// overlay it opens.
fn holds_one_child(tree: &NodeTree, runtime: &Node, node: &SemanticNode) -> bool {
    match &runtime.kind {
        NodeKind::Popover(popup) => {
            !node.children.is_empty() && !tree.node(*popup.trigger).semantic_hidden
        }
        _ => node.children.len() == 1,
    }
}

/// Whether a node only lays out one child: no name, input or state of its own.
fn wraps_one_control(tree: &NodeTree, node: &SemanticNode) -> bool {
    let Some(id) = node.pointer_node.filter(|id| tree.is_valid(*id)) else {
        return false;
    };
    let runtime = tree.node(id);
    holds_one_child(tree, runtime, node)
        && matches!(node.role, SemanticRole::Group | SemanticRole::Generic)
        && node.name.is_none()
        && node.expanded.is_none()
        && !takes_input(runtime)
}

fn resolve_semantic_actions(
    tree: &NodeTree,
    node: &Node,
    clipped_bounds: Rect,
    expanded: Option<bool>,
    children: &[SemanticNode],
    actions: &mut Vec<SemanticAction>,
) -> Option<NodeId> {
    if let Some(expanded) = expanded
        && (!matches!(node.kind, NodeKind::CustomWidget(_))
            || actions.contains(&SemanticAction::Click))
    {
        actions.push(if expanded {
            SemanticAction::Collapse
        } else {
            SemanticAction::Expand
        });
    }
    // The popup owns expansion and the committed value. The trigger owns
    // keyboard focus, including when automation targets the composite's ID.
    if node.semantic_role == Some(SemanticRole::ComboBox)
        && let NodeKind::Popover(popup) = &node.kind
        && children.iter().any(|child| {
            child.runtime_node == Some(*popup.trigger)
                && child.enabled
                && child.actions.contains(&SemanticAction::Focus)
        })
    {
        actions.push(SemanticAction::Focus);
        return Some(*popup.trigger);
    }
    if node.semantic_role.is_some()
        && actions.is_empty()
        && let Some(target) = children.iter().find_map(first_action_target)
    {
        *actions = target.actions.clone();
        // The pointer goes to the centre, where a toolbar may have a gap or another button.
        let (x, y) = click_point(clipped_bounds);
        let lands = || {
            matches!(
                (click_landing(tree, node.id, x, y), target.runtime_node),
                (Some(ClickLanding::Node(hit)), Some(target)) if tree.is_descendant(target, hit)
            )
        };
        if clipped_bounds.contains(x, y) && !lands() {
            actions.retain(|action| *action == SemanticAction::Focus);
        }
        return target.runtime_node;
    }
    Some(node.id)
}

/// Whether a pointer click on this node lands on its only child, which accepts it.
///
/// Pointer wrappers such as `DragSource`, `DropTarget`, `PanView`, or a single-child `Frame`
/// have no click behavior of their own, but a click at their center reaches the child. A
/// selector naming the wrapper should be clickable exactly when that click does something.
///
/// The point is routed the way the pointer dispatcher routes a left click: through
/// [`NodeTree::hit_test`], so overlays, clipping, and per-cell hit-test refinements (a
/// `MouseRegion::hit_test`, a `Frame` border, a `Graph` node shape) decide where it lands, and
/// then through the final left-click target resolution, so a capturing ancestor wins. A
/// usable scrollbar under the point takes the press first, as it does in dispatch.
fn click_reaches_only_child(
    tree: &NodeTree,
    id: NodeId,
    actions: &[SemanticAction],
    clipped_bounds: Rect,
    children: &[SemanticNode],
) -> bool {
    if actions.contains(&SemanticAction::Click) {
        return false;
    }
    let child = match (&tree.node(id).kind, children) {
        // What the popover opens is not laid out in it.
        (NodeKind::Popover(popup), [child, ..]) if child.pointer_node == Some(*popup.trigger) => {
            child
        }
        (_, [child]) => child,
        _ => return false,
    };
    if !child.enabled || !child.actions.contains(&SemanticAction::Click) {
        return false;
    }
    let (x, y) = click_point(clipped_bounds);
    if !child.clipped_bounds.contains(x, y) {
        return false;
    }
    // Root the check at the child itself, not the wrapper: a hoisted portal stays a runtime
    // descendant of the wrapper while being left out of its semantic children, so a hit on its
    // overlay content is not a click on the child. A synthetic child (a list row) points back
    // at its producer, which is not a separate subtree to land in.
    let Some(child_runtime) = child.runtime_node.filter(|runtime| *runtime != id) else {
        return false;
    };
    matches!(
        click_landing(tree, id, x, y),
        Some(ClickLanding::Node(target)) if tree.is_descendant(child_runtime, target)
    )
}

/// What a left press at a cell acts on.
enum ClickLanding {
    Scrollbar(NodeId),
    Node(NodeId),
}

/// Route a plain left click at `(x, y)` in `id` the way the pointer dispatcher does, apart from
/// what is drawn over `id`: that makes it `covered` and leaves its actions alone.
fn click_landing(tree: &NodeTree, id: NodeId, x: i16, y: i16) -> Option<ClickLanding> {
    tree.as_plain_click(|| {
        // Where nothing covers `id`, a hit inside it is the one the whole tree gives.
        let around =
            || (!tree.is_drawn_over(id, MouseButton::Left, x, y)).then(|| tree.hit_test(x, y));
        let hit = tree.hit_test_within(id, x, y).or_else(|| around()?);
        resolve_click_landing(tree, hit, x, y)
    })
}

fn resolve_click_landing(
    tree: &NodeTree,
    hit: Option<NodeId>,
    x: i16,
    y: i16,
) -> Option<ClickLanding> {
    let (px, py) = (u16::try_from(x).ok()?, u16::try_from(y).ok()?);
    // A scrollbar that can start a drag consumes the press before any widget click. One with
    // nothing to scroll lets the click fall through, so only a usable scrollbar blocks it.
    if let Some(scrollbar) = tree.scrollbar_target_at(x, y)
        && crate::app::input::scrollbar::start_drag(tree, scrollbar.id, scrollbar.axis, px, py)
            .is_some()
    {
        return Some(ClickLanding::Scrollbar(scrollbar.id));
    }
    // Dispatch then lets an ancestor `MouseRegion::capture_click` take the click from the
    // deepest hit, so check the final target a real left click resolves to. Automation
    // clicks carry no modifiers.
    let target = crate::app::input::mouse::resolve_left_click_target(
        tree,
        hit?,
        px,
        py,
        crate::core::event::KeyMods::NONE,
    );
    Some(ClickLanding::Node(target))
}

/// Widgets the pointer reaches for something other than a click: a wheel, a drag, or tabs and
/// labels in the border. Only the cell under the pointer says whether a click does anything.
fn click_depends_on_point(node: &Node) -> bool {
    node.has_on_click()
        && matches!(
            node.kind,
            NodeKind::ScrollView(_)
                | NodeKind::PanView(_)
                | NodeKind::Splitter(_)
                | NodeKind::DragSource(_)
                | NodeKind::DropTarget(_)
                | NodeKind::MouseRegion(_)
                | NodeKind::DocumentView(_)
                | NodeKind::VStack(_)
                | NodeKind::Frame(_)
        )
}

/// Whether a region runs a callback of its own for a press and release in place. Its drag
/// callbacks wait for the pointer to move.
fn region_takes_click(region: &crate::widgets::internal::MouseRegionNode) -> bool {
    region.enabled
        && !region.click_through
        && (region.on_click.is_some()
            || region.on_mouse_down.is_some()
            || region.on_mouse_up.is_some())
}

/// Whether a click at `(x, y)` in a document reaches a callback, its own or one around it.
fn document_takes_click(tree: &NodeTree, id: NodeId, x: i16, y: i16) -> bool {
    use crate::app::input::mouse;
    let (Ok(px), Ok(py)) = (u16::try_from(x), u16::try_from(y)) else {
        return false;
    };
    let actions = mouse::gather_hit_actions(tree, id, px, py, crate::core::event::KeyMods::NONE);
    #[cfg(feature = "diff-view")]
    if actions.diff_context_separator_click.is_some()
        || actions.diff_line_click.is_some()
        || actions.diff_line_range_start.is_some()
    {
        return true;
    }
    actions.document_click.is_some()
        || matches!(&tree.node(id).kind, NodeKind::DocumentView(doc) if doc.passthrough_clicks)
            && mouse::find_ancestor_on_click(tree, id).is_some()
}

/// Whether a click at the center of a widget's visible part changes anything: a scrollbar or
/// border tab under it, a control inside, focus, or a clickable region around it.
fn click_has_effect(tree: &NodeTree, id: NodeId, clipped_bounds: Rect) -> bool {
    use crate::app::input::{focus, mouse};
    let (x, y) = click_point(clipped_bounds);
    if !clipped_bounds.contains(x, y) {
        return false;
    }
    // Whether something else covers the region is reported on its own.
    if let NodeKind::MouseRegion(region) = &tree.node(id).kind
        && region_takes_click(region)
        && let (Ok(px), Ok(py)) = (u16::try_from(x), u16::try_from(y))
        && mouse::mouse_region_accepts_point(region, tree.node(id).rect, px, py)
    {
        return true;
    }
    let target = match click_landing(tree, id, x, y) {
        Some(ClickLanding::Scrollbar(scrollbar)) => return tree.is_descendant(id, scrollbar),
        Some(ClickLanding::Node(target)) => target,
        None => return false,
    };
    if !tree.is_descendant(id, target) && !tree.is_descendant(target, id) {
        return false;
    }
    let node = tree.node(target);
    if let NodeKind::Splitter(splitter) = &node.kind {
        // A press takes no focus here. It picks the handle the arrow keys resize.
        return node.is_focusable() && splitter.handle_rects.len() > 1;
    }
    let takes_focus = tree.allows_pointer_focus(target)
        && !focus::in_excluded_scope(tree, target)
        && focus::pointer_focus_target(tree, target).is_some();
    takes_focus
        || match &node.kind {
            NodeKind::ScrollView(_) | NodeKind::PanView(_) => false,
            NodeKind::DragSource(_) | NodeKind::DropTarget(_) => {
                mouse::find_ancestor_on_click(tree, target).is_some()
            }
            NodeKind::MouseRegion(region) => region_takes_click(region),
            NodeKind::DocumentView(_) => document_takes_click(tree, target, x, y),
            NodeKind::VStack(_) => mouse::border_tab_at(node, x, y).is_some(),
            NodeKind::Frame(frame) => frame.has_clickable_chrome_at(node.rect, x, y),
            _ => supports_semantic_click(node),
        }
}

/// The cell a pointer operation on `bounds` targets: its center.
pub(crate) fn click_point(bounds: Rect) -> (i16, i16) {
    let x = i32::from(bounds.x) + i32::from(bounds.w / 2);
    let y = i32::from(bounds.y) + i32::from(bounds.h / 2);
    (
        i16::try_from(x).unwrap_or(i16::MAX),
        i16::try_from(y).unwrap_or(i16::MAX),
    )
}

const SYNTHETIC_LIST_ITEM: u8 = 1;
const SYNTHETIC_TABLE_HEADER_ROW: u8 = 2;
const SYNTHETIC_TABLE_HEADER_CELL: u8 = 3;
const SYNTHETIC_TABLE_ROW: u8 = 4;
const SYNTHETIC_TABLE_CELL: u8 = 5;
const SYNTHETIC_TABLE_RESIZE: u8 = 8;
const SYNTHETIC_TAB: u8 = 6;
const SYNTHETIC_ANNOUNCEMENT: u8 = 7;
const SYNTHETIC_INPUT_ERROR: u8 = 9;
const NODE_ITEM: u8 = 10;
const SYNTHETIC_BORDER_TABS: u8 = 11;

#[allow(clippy::too_many_arguments)]
fn synthetic_semantic_children(
    tree: &NodeTree,
    windowed: bool,
    node: &Node,
    clipped_bounds: Rect,
    viewport: Rect,
    enabled: bool,
    overlay_order: Option<u64>,
    used_ids: &mut HashSet<u64>,
) -> Vec<SemanticNode> {
    match &node.kind {
        NodeKind::List(list) => {
            let content = node.rect.inner(list.border, list.padding);
            let top_indicator = u16::from(list.show_scroll_indicators && list.top_indicator);
            let mut line = top_indicator;
            list.items
                .iter()
                .enumerate()
                .skip(list.offset)
                .map(|(index, item)| {
                    let height = u16::try_from(crate::widgets::list::utils::list_item_height(item))
                        .unwrap_or(u16::MAX)
                        .max(1);
                    let bounds = Rect {
                        x: content.x,
                        y: content
                            .y
                            .saturating_add(i16::try_from(line).unwrap_or(i16::MAX)),
                        w: content.w,
                        h: height,
                    };
                    line = line.saturating_add(height);
                    let sem = item.semantic.as_deref();
                    let role = sem.and_then(|s| s.role).unwrap_or(SemanticRole::ListItem);
                    let name = if let Some(override_name) = sem.and_then(|s| s.name.as_ref()) {
                        Some(override_name.to_string())
                    } else if role == SemanticRole::Separator {
                        None
                    } else {
                        Some(
                            item.spans
                                .iter()
                                .map(|span| span.content.as_ref())
                                .collect::<String>(),
                        )
                    };
                    let item_enabled = enabled && !item.disabled;
                    let selectable = item.is_selectable();
                    let selected = (selectable || item.disabled)
                        .then(|| list.selected.map(|selected| selected == index))
                        .flatten();
                    let actions = if selectable && item_enabled {
                        semantic_actions(node)
                    } else {
                        Vec::new()
                    };
                    let id = synthetic_semantic_id(
                        node.id,
                        SYNTHETIC_LIST_ITEM,
                        ItemKey::new(index, list.items.identity(item)),
                        ItemKey::At(0),
                        used_ids,
                    );
                    let mut synth = synthetic_node(
                        id,
                        role,
                        name,
                        selected,
                        bounds,
                        clipped_bounds,
                        viewport,
                        item_enabled,
                        actions,
                        node.id,
                        overlay_order,
                        Vec::new(),
                    );
                    if let Some(sem) = sem {
                        synth.description = sem.description.as_ref().map(ToString::to_string);
                        synth.expanded = sem.expanded;
                        synth.checked = sem.checked;
                        synth.level = sem.level;
                        if role == SemanticRole::TreeItem && item_enabled {
                            if sem.expanded == Some(false) {
                                synth.actions.push(SemanticAction::Expand);
                            } else if sem.expanded == Some(true) {
                                synth.actions.push(SemanticAction::Collapse);
                            }
                        }
                    }
                    synth
                })
                .collect()
        }
        NodeKind::Table(table) => table::project(
            node,
            table,
            tree.ancestor_frame_integrated_vscrollbar_x(node.parent),
            clipped_bounds,
            viewport,
            enabled,
            overlay_order,
            used_ids,
            windowed,
        ),
        NodeKind::Tabs(tabs) => {
            let content = node.rect.inner(tabs.border, tabs.padding);
            let spans = crate::widgets::Tabs::tab_spans(
                &tabs.tabs,
                tabs.divider,
                tabs.overflow,
                usize::from(content.w),
            );
            let identities = sibling_identities(tabs.tabs.iter().map(|tab| tab.id.as_ref()));
            tabs.tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| {
                    let (offset, width) = spans
                        .iter()
                        .find(|(span_index, _, _)| *span_index == index)
                        .map_or((content.w, 0), |(_, x, w)| (*x, *w));
                    let id = synthetic_semantic_id(
                        node.id,
                        SYNTHETIC_TAB,
                        ItemKey::new(index, identities[index]),
                        ItemKey::At(0),
                        used_ids,
                    );
                    synthetic_node(
                        id,
                        SemanticRole::Tab,
                        Some(tab.label.to_string()),
                        Some(tabs.selected == Some(index)),
                        Rect {
                            x: content
                                .x
                                .saturating_add(i16::try_from(offset).unwrap_or(i16::MAX)),
                            y: content.y,
                            w: width,
                            h: content.h.min(1),
                        },
                        clipped_bounds,
                        viewport,
                        enabled && tab.selectable(),
                        if enabled && tab.selectable() {
                            semantic_actions(node)
                        } else {
                            Vec::new()
                        },
                        node.id,
                        overlay_order,
                        Vec::new(),
                    )
                })
                .collect()
        }
        NodeKind::DraggableTabBar(tabs) => (tabs.dispatch.project_semantic_children)(
            node,
            tabs,
            clipped_bounds,
            viewport,
            enabled,
            overlay_order,
            used_ids,
        ),
        _ => Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn synthetic_node(
    id: SemanticNodeId,
    role: SemanticRole,
    name: Option<String>,
    selected: Option<bool>,
    bounds: Rect,
    ancestor_clip: Rect,
    viewport: Rect,
    enabled: bool,
    actions: Vec<SemanticAction>,
    runtime_node: NodeId,
    overlay_order: Option<u64>,
    children: Vec<SemanticNode>,
) -> SemanticNode {
    let clipped_bounds = bounds.intersection(&ancestor_clip).intersection(&viewport);
    let in_view = clipped_bounds.w > 0 && clipped_bounds.h > 0;
    SemanticNode {
        table: None,
        id,
        automation_id: None,
        role,
        name,
        description: None,
        value: None,
        range: None,
        text: None,
        live: SemanticLive::Off,
        focused: false,
        enabled,
        read_only: false,
        invalid: false,
        busy: false,
        modal: false,
        selected,
        expanded: None,
        level: None,
        checked: None,
        bounds,
        clipped_bounds,
        in_view,
        covered: false,
        actionable: enabled && in_view && !actions.is_empty(),
        actions,
        children,
        overlay_order,
        runtime_node: Some(runtime_node),
        pointer_node: Some(runtime_node),
        opened: None,
        right_click_closes: false,
        name_is_borrowed: false,
    }
}

fn first_action_target(node: &SemanticNode) -> Option<&SemanticNode> {
    if !node.actions.is_empty() {
        return Some(node);
    }
    node.children.iter().find_map(first_action_target)
}

fn default_live_for_role(role: SemanticRole) -> SemanticLive {
    match role {
        SemanticRole::Alert => SemanticLive::Assertive,
        SemanticRole::Status => SemanticLive::Polite,
        _ => SemanticLive::Off,
    }
}

fn role_for_node(node: &Node) -> SemanticRole {
    match &node.kind {
        NodeKind::Graph(_)
        | NodeKind::Flowchart(_)
        | NodeKind::SequenceDiagram(_)
        | NodeKind::StateDiagram(_)
        | NodeKind::ClassDiagram(_)
        | NodeKind::ErDiagram(_)
        | NodeKind::GanttDiagram(_)
        | NodeKind::Chart(_)
        | NodeKind::Sparkline(_)
        | NodeKind::Heatmap(_) => SemanticRole::Image,
        NodeKind::Text(_) => SemanticRole::Text,
        #[cfg(feature = "big-text")]
        NodeKind::BigText(_) => SemanticRole::Heading,
        NodeKind::Button(_) => SemanticRole::Button,
        NodeKind::Input(input) if input.mask.is_none() && node.numeric_range().is_some() => {
            SemanticRole::SpinButton
        }
        NodeKind::Input(_) => SemanticRole::TextBox,
        NodeKind::TextArea(_) => SemanticRole::TextArea,
        NodeKind::HexArea(_) => SemanticRole::HexArea,
        NodeKind::Checkbox(_) => SemanticRole::Checkbox,
        NodeKind::List(_) => SemanticRole::List,
        NodeKind::Table(_) => SemanticRole::Table,
        NodeKind::Tabs(_) | NodeKind::DraggableTabBar(_) => SemanticRole::TabList,
        NodeKind::Frame(_) => SemanticRole::Group,
        NodeKind::ScrollView(_) | NodeKind::DocumentView(_) => SemanticRole::ScrollView,
        NodeKind::ProgressBar(_) => SemanticRole::ProgressBar,
        NodeKind::Slider(_) => SemanticRole::Slider,
        NodeKind::Spinner(_) => SemanticRole::Status,
        NodeKind::Splitter(_) if node.is_focusable() => SemanticRole::Separator,
        NodeKind::Divider(_) => SemanticRole::Separator,
        NodeKind::StatusBarLayout(_) => SemanticRole::Status,
        NodeKind::AsciiCanvas(_) => SemanticRole::Image,
        #[cfg(feature = "image")]
        NodeKind::Image(_) => SemanticRole::Image,
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(_) => SemanticRole::Terminal,
        NodeKind::Canvas(_)
        | NodeKind::Group(_)
        | NodeKind::Portal(_)
        | NodeKind::VStack(_)
        | NodeKind::HStack(_)
        | NodeKind::Grid(_)
        | NodeKind::Flow(_)
        | NodeKind::ZStack(_)
        | NodeKind::Center(_)
        | NodeKind::CenterPin(_)
        | NodeKind::Popover(_)
        | NodeKind::Splitter(_)
        | NodeKind::MouseRegion(_)
        | NodeKind::DragSource(_)
        | NodeKind::DropTarget(_)
        | NodeKind::EffectScope(_)
        | NodeKind::Animated(_) => SemanticRole::Group,
        _ => SemanticRole::Generic,
    }
}

fn name_for_node(node: &Node) -> Option<String> {
    match &node.kind {
        NodeKind::Graph(_) => Some("Rooted tree".into()),
        NodeKind::Flowchart(_) => Some("Flowchart".into()),
        NodeKind::SequenceDiagram(_) => Some("Sequence diagram".into()),
        NodeKind::StateDiagram(_) => Some("State diagram".into()),
        NodeKind::ClassDiagram(_) => Some("Class diagram".into()),
        NodeKind::ErDiagram(_) => Some("Entity relationship diagram".into()),
        NodeKind::GanttDiagram(_) => Some("Gantt chart".into()),
        NodeKind::Chart(_) => Some("Chart".into()),
        NodeKind::Sparkline(_) => Some("Sparkline".into()),
        NodeKind::Heatmap(_) => Some("Heatmap".into()),
        NodeKind::Text(text) => Some(
            text.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect(),
        ),
        #[cfg(feature = "big-text")]
        NodeKind::BigText(big) => Some(big.text.plain_content().into_owned()),
        #[cfg(feature = "image")]
        NodeKind::Image(image) => image
            .alt
            .as_deref()
            .filter(|alt| !alt.trim().is_empty())
            .map(str::to_owned),
        NodeKind::Button(button) => Some(button.label.to_string()),
        NodeKind::Input(input) => input.placeholder.as_ref().map(ToString::to_string),
        NodeKind::TextArea(text_area) => text_area.placeholder.as_ref().map(ToString::to_string),
        NodeKind::Checkbox(checkbox) => checkbox.label.as_ref().map(ToString::to_string),
        NodeKind::Splitter(split) if node.is_focusable() => Some(
            split
                .split_id
                .as_deref()
                .unwrap_or("Resize panes")
                .to_owned(),
        ),
        NodeKind::Slider(slider) => slider.label.clone(),
        NodeKind::ProgressBar(progress) => progress.label.clone(),
        NodeKind::Spinner(spinner) => spinner.label.as_ref().map(ToString::to_string),
        NodeKind::List(list) => list.title.as_ref().map(ToString::to_string),
        NodeKind::Frame(frame) => frame
            .header
            .left
            .as_ref()
            .map(|label| label.content.plain_content().into_owned()),
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(terminal) => terminal
            .screen
            .as_ref()
            .and_then(crate::TerminalScreenHandle::title)
            .filter(|title| !title.is_empty()),
        _ => None,
    }
}

fn description_for_node(node: &Node, sensitive: bool) -> Option<String> {
    match &node.kind {
        NodeKind::CustomWidget(custom) => custom.widget.description.as_deref().map(str::to_owned),
        NodeKind::Splitter(split) if node.is_focusable() => {
            let keys = match split.orientation {
                crate::Orientation::Vertical => "Left and Right resize, Up and Down select a handle",
                crate::Orientation::Horizontal => "Up and Down resize, Left and Right select a handle",
            };
            Some(format!("{keys}. Home resets."))
        }
        NodeKind::DragSource(_) if node.is_focusable() => Some("Space picks up or drops. Arrows select a target. Home and End choose before or after. Escape cancels.".into()),
        NodeKind::Input(input) => input.error.as_ref().map(ToString::to_string),
        kind if !sensitive
            && node.is_focusable()
            && diagrams::interactive(kind) =>
        {
            diagrams::summary(kind, false)
        }
        NodeKind::Popover(popup) if matches!(popup.committed, Some((_, true))) => {
            Some("Selected option is disabled".into())
        }
        _ => None,
    }
}

fn is_read_only_node(node: &Node) -> bool {
    match &node.kind {
        NodeKind::Input(input) => input.read_only,
        NodeKind::TextArea(text_area) => text_area.read_only,
        NodeKind::HexArea(hex) => !hex.editable(),
        NodeKind::DocumentView(_) => true,
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(_) => true,
        _ => false,
    }
}

fn is_invalid_node(node: &Node) -> bool {
    match &node.kind {
        NodeKind::GanttDiagram(chart) => chart.render_rows.is_err(),
        NodeKind::Input(input) => input.error.is_some(),
        _ => false,
    }
}

fn range_for_node(tree: &NodeTree, node: &Node) -> Option<SemanticRange> {
    match &node.kind {
        NodeKind::Scrollbar(scrollbar) => {
            let (view, metrics) = tree.linked_scrollbar(node.id)?;
            let offset = tree.node(view).scroll_offset(scrollbar.axis);
            Some(SemanticRange::new(
                Some(offset.min(metrics.max_offset) as f64),
                0.0,
                metrics.max_offset as f64,
                None,
            ))
        }
        NodeKind::Slider(slider) => Some(SemanticRange::new(
            Some(slider.value),
            slider.min,
            slider.max,
            Some(slider.key_step),
        )),
        NodeKind::ProgressBar(progress) => Some(SemanticRange::new(
            Some(progress.progress),
            0.0,
            1.0,
            progress.step,
        )),
        NodeKind::Input(input) if input.mask.is_none() => node.numeric_range(),
        _ => None,
    }
}

fn value_for_node(node: &Node) -> Option<SemanticValue> {
    if node.semantic_value_sensitive {
        return Some(SemanticValue::redacted(ValueSensitivity::Sensitive));
    }
    if let Some(value) = node
        .semantic_detail
        .as_ref()
        .and_then(|detail| detail.value.as_deref())
    {
        return Some(SemanticValue::public(value));
    }
    match &node.kind {
        NodeKind::Popover(popup) => popup
            .committed
            .as_ref()
            .map(|(value, _)| SemanticValue::public(value.to_string())),
        NodeKind::Input(input) if input.mask.is_some() => {
            Some(SemanticValue::redacted(ValueSensitivity::Masked))
        }
        NodeKind::Input(input) => Some(SemanticValue::public(input.value.to_string())),
        NodeKind::CustomWidget(custom) => custom.widget.value.as_deref().map(SemanticValue::public),
        NodeKind::TextArea(text_area) => Some(SemanticValue::public(text_area.value.to_string())),
        NodeKind::Splitter(split) if node.is_focusable() => {
            let index = split.selected_handle;
            let unit = match split.orientation {
                crate::Orientation::Vertical => "columns",
                crate::Orientation::Horizontal => "rows",
            };
            Some(SemanticValue::public(format!(
                "Handle {} of {}, {} and {} {unit}",
                index + 1,
                split.handle_rects.len(),
                split.pane_sizes.get(index)?,
                split.pane_sizes.get(index + 1)?
            )))
        }
        NodeKind::DragSource(source) if source.keyboard_dragging => {
            Some(SemanticValue::public("Picked up"))
        }
        NodeKind::DropTarget(target) => target.keyboard_insertion.map(|side| {
            SemanticValue::public(match side {
                crate::DropInsertion::Before => "Insert before",
                crate::DropInsertion::After => "Insert after",
            })
        }),
        NodeKind::HexArea(hex) => {
            let len = hex.bytes.len();
            let mut summary = format!("{len} bytes");
            if len > 0 {
                summary.push_str(&format!(", offset {}", hex.cursor));
                if let Some(anchor) = hex.anchor {
                    summary.push_str(&format!(", {} selected", anchor.abs_diff(hex.cursor) + 1));
                }
            }
            Some(SemanticValue::public(summary))
        }
        NodeKind::Slider(slider) => Some(SemanticValue::public(slider.value.to_string())),
        NodeKind::ProgressBar(progress) => {
            Some(SemanticValue::public(progress.progress.to_string()))
        }
        kind => diagrams::summary(kind, node.is_focusable())
            .or_else(|| charts::summary(kind))
            .map(SemanticValue::public),
    }
}

fn byte_offset_to_char_index(text: &str, byte_offset: usize) -> usize {
    let mut clamped = byte_offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    text[..clamped].chars().count()
}

fn byte_offset_to_line_char(text: &str, byte_offset: usize) -> SemanticTextPosition {
    let mut clamped = byte_offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |pos| pos + 1);
    let character = prefix[line_start..].chars().count();
    SemanticTextPosition { line, character }
}

fn text_for_node(node: &Node) -> Option<SemanticText> {
    if node.semantic_value_sensitive {
        return None;
    }
    match &node.kind {
        NodeKind::Input(input) => {
            let masked = input.mask.is_some();
            let text = if let Some(mask_char) = input.mask {
                let len = input.value.chars().count();
                let mut buf = String::with_capacity(len * mask_char.len_utf8());
                for _ in 0..len {
                    buf.push(mask_char);
                }
                buf
            } else {
                input.value.to_string()
            };
            let cursor_char = byte_offset_to_char_index(&input.value, input.cursor);
            let caret = SemanticTextPosition {
                line: 0,
                character: cursor_char,
            };
            let selection_anchor = input
                .anchor
                .map(|anchor| SemanticTextPosition {
                    line: 0,
                    character: byte_offset_to_char_index(&input.value, anchor),
                })
                .unwrap_or(caret);
            let bounds = input.pointer_text_rect(node.rect);
            Some(SemanticText {
                lines: vec![SemanticTextLine {
                    text,
                    marker: None,
                    soft_wrapped: false,
                    bounds: Some(bounds),
                }],
                caret: Some(caret),
                selection_anchor: Some(selection_anchor),
                read_only: input.read_only || input.on_change.is_none(),
                multiline: false,
                masked,
            })
        }
        NodeKind::TextArea(text_area) => {
            // Keep selection coordinates in the source while assigning bounds
            // only to rows the editor actually draws in its viewport.
            let content = text_area.content_rect(node.rect);
            let mut rows = text_area
                .visual_cache
                .latest_lines()
                .unwrap_or_default()
                .iter()
                .skip(text_area.scroll_offset)
                .take(usize::from(content.h))
                .enumerate()
                .filter(|(_, row)| !row.is_wrap_padding())
                .peekable();
            let lines: Vec<SemanticTextLine> = text_area
                .value
                .split('\n')
                .enumerate()
                .map(|(idx, line)| {
                    let mut bounds: Option<Rect> = None;
                    while let Some((row, _)) = rows.next_if(|(_, row)| row.line_num == idx + 1) {
                        let rect = bounds.get_or_insert_with(|| Rect {
                            x: content.x,
                            y: content
                                .y
                                .saturating_add(i16::try_from(row).unwrap_or(i16::MAX)),
                            w: content.w,
                            h: 0,
                        });
                        rect.h += 1;
                    }
                    SemanticTextLine {
                        text: line.to_owned(),
                        marker: gutter_marker(text_area.gutter_lines.as_deref(), idx),
                        soft_wrapped: false,
                        bounds,
                    }
                })
                .collect();
            let caret = byte_offset_to_line_char(&text_area.value, text_area.cursor);
            let selection_anchor = text_area
                .anchor
                .map(|anchor| byte_offset_to_line_char(&text_area.value, anchor))
                .unwrap_or(caret);
            Some(SemanticText {
                lines,
                caret: Some(caret),
                selection_anchor: Some(selection_anchor),
                read_only: text_area.read_only || text_area.on_change.is_none(),
                multiline: true,
                masked: false,
            })
        }
        NodeKind::DocumentView(dv) => Some(document_view_semantic_text(node.rect, dv)),
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(terminal) => Some(terminal_semantic_text(node.rect, terminal)),
        _ => None,
    }
}

fn document_view_offset_to_position(
    dv: &crate::widgets::document_view::node::DocumentViewNode,
    byte_offset: usize,
) -> SemanticTextPosition {
    let cache = &dv.visual_cache;
    if cache.line_texts.is_empty() {
        return byte_offset_to_line_char(&dv.value, byte_offset);
    }
    let clamped = byte_offset.min(cache.flat_text.len());
    let line_idx = match cache.line_starts.binary_search(&clamped) {
        Ok(idx) => {
            // If multiple zero-length rows share the same start offset, pick the last one whose
            // start equals `clamped` so selection lands on the content row rather than chrome.
            let mut idx = idx;
            while idx + 1 < cache.line_starts.len() && cache.line_starts[idx + 1] == clamped {
                idx += 1;
            }
            idx
        }
        Err(next) => next.saturating_sub(1),
    };
    let line_idx = line_idx.min(cache.line_texts.len().saturating_sub(1));
    let start = cache.line_starts.get(line_idx).copied().unwrap_or(0);
    let line_text = &cache.line_texts[line_idx];
    let local_bytes = clamped.saturating_sub(start);
    let character = byte_offset_to_char_index(line_text, local_bytes);
    SemanticTextPosition {
        line: line_idx,
        character,
    }
}

/// The words of one custom gutter row, or `None` when it is blank.
fn gutter_marker(gutter: Option<&Vec<Vec<crate::style::Span>>>, line: usize) -> Option<String> {
    let painted: String = gutter?
        .get(line)?
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    let words: Vec<_> = painted.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn document_view_semantic_text(
    rect: Rect,
    dv: &crate::widgets::document_view::node::DocumentViewNode,
) -> SemanticText {
    let inner = rect.inner(dv.border, dv.padding);
    let layout = dv.content_layout(inner);
    let scroll = dv.scroll_override.unwrap_or(dv.scroll_offset);
    let cache = &dv.visual_cache;

    let lines = if !cache.line_texts.is_empty() {
        let count = cache.line_texts.len();
        cache
            .line_texts
            .iter()
            .enumerate()
            .map(|(idx, line)| {
                let bounds = idx
                    .checked_sub(scroll)
                    .filter(|&row| row < usize::from(layout.content_height))
                    .map(|row| Rect {
                        x: layout.content_x,
                        y: layout
                            .content_y
                            .saturating_add(i16::try_from(row).unwrap_or(i16::MAX)),
                        w: layout.content_width,
                        h: 1,
                    });
                let soft_wrapped = idx + 1 < count && cache.newline_after(idx).is_none();
                // Later rows of a wrapped line sit beside a blank gutter.
                let source = cache.source_line_map.get(idx);
                let starts = idx == 0 || cache.source_line_map.get(idx - 1) != source;
                let marker = source
                    .filter(|_| starts)
                    .and_then(|&source| gutter_marker(dv.gutter_lines.as_deref(), source));
                SemanticTextLine {
                    text: line.to_string(),
                    marker,
                    soft_wrapped,
                    bounds,
                }
            })
            .collect()
    } else {
        dv.value
            .split('\n')
            .enumerate()
            .map(|(idx, line)| {
                let bounds = idx
                    .checked_sub(scroll)
                    .filter(|&row| row < usize::from(layout.content_height))
                    .map(|row| Rect {
                        x: layout.content_x,
                        y: layout
                            .content_y
                            .saturating_add(i16::try_from(row).unwrap_or(i16::MAX)),
                        w: layout.content_width,
                        h: 1,
                    });
                SemanticTextLine {
                    text: line.to_owned(),
                    marker: gutter_marker(dv.gutter_lines.as_deref(), idx),
                    soft_wrapped: false,
                    bounds,
                }
            })
            .collect()
    };

    let (caret, selection_anchor) = match dv.selection_anchor {
        Some(anchor) => (
            Some(document_view_offset_to_position(dv, dv.selection_cursor)),
            Some(document_view_offset_to_position(dv, anchor)),
        ),
        None => (None, None),
    };

    SemanticText {
        lines,
        caret,
        selection_anchor,
        read_only: true,
        multiline: true,
        masked: false,
    }
}

#[cfg(feature = "terminal")]
fn terminal_col_to_char_index(line: &str, target_col: usize) -> usize {
    use unicode_width::UnicodeWidthChar;

    let mut col = 0usize;
    for (char_idx, ch) in line.chars().enumerate() {
        if col >= target_col {
            return char_idx;
        }
        col = col.saturating_add(ch.width().unwrap_or(0));
    }
    line.chars().count()
}

#[cfg(feature = "terminal")]
fn terminal_trim_row(raw: &str, min_cols: usize) -> String {
    use unicode_width::UnicodeWidthChar;

    let mut keep_bytes = 0usize;
    let mut col = 0usize;
    for (byte_idx, ch) in raw.char_indices() {
        let end = byte_idx + ch.len_utf8();
        let w = ch.width().unwrap_or(0);
        if ch != ' ' || col < min_cols {
            keep_bytes = end;
        }
        col = col.saturating_add(w);
    }
    raw[..keep_bytes].to_owned()
}

#[cfg(feature = "terminal")]
fn terminal_semantic_text(
    rect: Rect,
    terminal: &crate::widgets::internal::TerminalNode,
) -> SemanticText {
    let content = rect.inner(terminal.border, terminal.padding);
    let raw_rows: Vec<String> = if !terminal.lines.is_empty() {
        terminal
            .lines
            .iter()
            .map(|spans| {
                spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    } else if !terminal.text.is_empty() {
        terminal.text.split('\n').map(ToOwned::to_owned).collect()
    } else {
        vec![String::new()]
    };
    let row_count = raw_rows.len();

    // Determine optional viewport selection (anchor, focus) in (row, col) display coordinates.
    let viewport_sel: Option<((usize, usize), (usize, usize))> = terminal
        .selection
        .filter(|sel| terminal.scale == 1.0 && !sel.is_empty())
        .and_then(|sel| {
            let (start, end) = sel.normalized();
            let top = terminal
                .total_scrollback_rows
                .saturating_sub(terminal.scrollback_offset);
            let bottom = top.saturating_add(row_count.saturating_sub(1));
            if row_count == 0 || end.line < top || start.line > bottom {
                return None;
            }
            let project = |pos: crate::widgets::TerminalPos| -> (usize, usize) {
                let row = crate::viewport_row(
                    terminal.total_scrollback_rows,
                    terminal.scrollback_offset,
                    pos.line,
                );
                if row < 0 {
                    (0, 0)
                } else if (row as usize) >= row_count {
                    (row_count - 1, usize::MAX)
                } else {
                    (row as usize, pos.col)
                }
            };
            Some((project(sel.anchor), project(sel.cursor)))
        });

    let cursor_row_col = if terminal.scale == 1.0 && terminal.shows_caret() && row_count > 0 {
        let (r, c) = terminal
            .cursor_position_override
            .unwrap_or((terminal.cursor_row, terminal.cursor_col));
        let r = usize::from(r);
        (r < row_count).then_some((r, usize::from(c)))
    } else {
        None
    };

    let mut lines = Vec::with_capacity(row_count);
    for (row_idx, raw) in raw_rows.iter().enumerate() {
        let mut min_cols = 0usize;
        if let Some((cr, cc)) = cursor_row_col
            && cr == row_idx
        {
            min_cols = min_cols.max(cc);
        }
        if let Some(((ar, ac), (fr, fc))) = viewport_sel {
            if ar == row_idx && ac != usize::MAX {
                min_cols = min_cols.max(ac);
            }
            if fr == row_idx && fc != usize::MAX {
                min_cols = min_cols.max(fc);
            }
        }
        let text = terminal_trim_row(raw, min_cols);
        let soft_wrapped =
            terminal.wrapped_rows.get(row_idx).copied().unwrap_or(false) && row_idx + 1 < row_count;
        let bounds = (row_idx < usize::from(content.h)).then_some(Rect {
            x: content.x,
            y: content
                .y
                .saturating_add(i16::try_from(row_idx).unwrap_or(i16::MAX)),
            w: content.w,
            h: 1,
        });
        lines.push(SemanticTextLine {
            text,
            marker: None,
            soft_wrapped,
            bounds,
        });
    }

    let resolve_pos = |(row, col): (usize, usize)| -> SemanticTextPosition {
        let line_text = &lines[row].text;
        let character = if col == usize::MAX {
            line_text.chars().count()
        } else {
            terminal_col_to_char_index(line_text, col)
        };
        SemanticTextPosition {
            line: row,
            character,
        }
    };

    let (selection_anchor, caret) = if let Some((anchor, focus)) = viewport_sel {
        (Some(resolve_pos(anchor)), Some(resolve_pos(focus)))
    } else if let Some(cursor) = cursor_row_col {
        let pos = resolve_pos(cursor);
        (Some(pos), Some(pos))
    } else {
        (None, None)
    };

    SemanticText {
        lines,
        caret,
        selection_anchor,
        read_only: true,
        multiline: true,
        masked: false,
    }
}

fn states_for_node(node: &Node) -> (Option<bool>, Option<bool>, Option<SemanticChecked>) {
    match &node.kind {
        NodeKind::CustomWidget(custom) => (None, None, custom.widget.checked),
        NodeKind::Checkbox(checkbox) => {
            let checked = match checkbox.state {
                crate::widgets::CheckboxState::Unchecked => SemanticChecked::False,
                crate::widgets::CheckboxState::Checked => SemanticChecked::True,
                crate::widgets::CheckboxState::Indeterminate => SemanticChecked::Mixed,
            };
            (
                Some(matches!(checked, SemanticChecked::True)),
                None,
                Some(checked),
            )
        }
        NodeKind::List(list) => (list.selected.map(|_| true), None, None),
        NodeKind::Table(table) => (table.selected.map(|_| true), None, None),
        _ => (None, None, None),
    }
}

/// Whether a wheel tick up or down moves a `PanView`.
fn wheel_pans(tree: &NodeTree, id: NodeId) -> bool {
    use crate::app::input::handlers::pan_view::can_scroll;
    use crate::widgets::internal::ScrollAction;
    [ScrollAction::LineUp(1), ScrollAction::LineDown(1)]
        .into_iter()
        .any(|tick| can_scroll(tree, id, tick))
}

fn semantic_actions(node: &Node) -> Vec<SemanticAction> {
    let mut actions = Vec::new();
    if supports_semantic_click(node) {
        actions.push(SemanticAction::Click);
    }
    if node.is_focusable() {
        actions.push(SemanticAction::Focus);
    }
    match &node.kind {
        NodeKind::Input(input) => {
            if !input.read_only {
                actions.push(SemanticAction::SetValue);
                // The arrow keys that step a number input need focus.
                if node.is_focusable()
                    && node
                        .numeric_range()
                        .is_some_and(|range| range.step.is_some())
                {
                    actions.push(SemanticAction::Increment);
                    actions.push(SemanticAction::Decrement);
                }
            }
            actions.push(SemanticAction::SetTextSelection);
        }
        NodeKind::TextArea(text_area) => {
            if !text_area.read_only {
                actions.push(SemanticAction::SetValue);
            }
            actions.push(SemanticAction::SetTextSelection);
            actions.push(SemanticAction::Scroll);
        }
        NodeKind::Splitter(_) if node.is_focusable() => {
            actions.push(SemanticAction::Increment);
            actions.push(SemanticAction::Decrement);
        }
        NodeKind::Slider(slider) => {
            if slider.on_change.is_some() {
                actions.push(SemanticAction::SetValue);
                actions.push(SemanticAction::Increment);
                actions.push(SemanticAction::Decrement);
            }
        }
        NodeKind::ProgressBar(progress) if progress.on_change.is_some() => {
            actions.push(SemanticAction::SetValue);
        }
        NodeKind::HexArea(hex) if hex.on_scroll.is_some() => actions.push(SemanticAction::Scroll),
        NodeKind::Checkbox(_) => actions.push(SemanticAction::Toggle),
        NodeKind::ScrollView(_)
        | NodeKind::DocumentView(_)
        | NodeKind::List(_)
        | NodeKind::Table(_) => actions.push(SemanticAction::Scroll),
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(terminal) if terminal.scale == 1.0 => {
            actions.push(SemanticAction::SetTextSelection);
            if terminal.total_scrollback_rows > 0
                || terminal.on_scroll.is_some()
                || terminal.on_scroll_to.is_some()
            {
                actions.push(SemanticAction::Scroll);
            }
        }
        NodeKind::DragSource(_) | NodeKind::DropTarget(_) => actions.push(SemanticAction::Drag),
        NodeKind::DraggableTabBar(tabs)
            if tabs.on_reorder.is_some() || tabs.on_transfer.is_some() =>
        {
            actions.push(SemanticAction::Drag);
        }
        _ => {}
    }
    actions
}

pub(crate) fn project_draggable_tab_bar_children(
    node: &Node,
    tabs: &crate::widgets::internal::DraggableTabBarNode,
    clipped_bounds: Rect,
    viewport: Rect,
    enabled: bool,
    overlay_order: Option<u64>,
    used_ids: &mut HashSet<u64>,
) -> Vec<SemanticNode> {
    let content = node.rect.inner(tabs.border, tabs.padding);
    let (displayed, selected) = tabs.displayed_tabs();
    let layout = crate::widgets::DraggableTabBar::viewport_layout(
        &displayed,
        &tabs.display_options(),
        &tabs.viewport_options(usize::from(content.w)),
    );
    let identities = sibling_identities(displayed.iter().map(|tab| tab.id.as_ref()));
    displayed
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let (offset, width) = layout
                .visible_tabs
                .iter()
                .find(|visible| visible.index == index)
                .map_or((content.w, 0), |visible| {
                    let width = visible.end.saturating_sub(visible.start);
                    (
                        u16::try_from(visible.start).unwrap_or(u16::MAX),
                        u16::try_from(width).unwrap_or(u16::MAX),
                    )
                });
            let id = synthetic_semantic_id(
                node.id,
                SYNTHETIC_TAB,
                ItemKey::new(index, identities[index]),
                ItemKey::At(0),
                used_ids,
            );
            let action = tab.kind == crate::widgets::DraggableTabKind::Action;
            let enabled = enabled && !tab.disabled;
            let mut actions = Vec::new();
            if enabled {
                let selectable = crate::widgets::draggable_tab_bar::is_selectable_tab(tab);
                if tabs.on_click.is_some()
                    || (action && tabs.on_action.is_some())
                    || (selectable && tabs.on_select.is_some())
                {
                    actions.push(SemanticAction::Click);
                }
                if tabs.draggable
                    && crate::widgets::draggable_tab_bar::is_reorderable_tab(tab)
                    && (tabs.on_reorder.is_some()
                        || tabs.on_transfer.is_some()
                        || tabs.on_drag_start.is_some())
                {
                    actions.push(SemanticAction::Drag);
                }
            }
            let mut node = synthetic_node(
                id,
                if action {
                    SemanticRole::Button
                } else {
                    SemanticRole::Tab
                },
                Some(tab.label.to_string()),
                (!action).then_some(selected == Some(index)),
                Rect {
                    x: content
                        .x
                        .saturating_add(i16::try_from(offset).unwrap_or(i16::MAX)),
                    y: content.y,
                    w: width,
                    h: content.h.min(1),
                },
                clipped_bounds,
                viewport,
                enabled,
                actions,
                node.id,
                overlay_order,
                Vec::new(),
            );
            node.description = tab.semantic_description.as_ref().map(ToString::to_string);
            node
        })
        .collect()
}

fn supports_semantic_click(node: &Node) -> bool {
    match &node.kind {
        NodeKind::CustomWidget(custom) => {
            !custom.widget.disabled && custom.widget.on_click.is_some()
        }
        NodeKind::List(list) => {
            list.on_select.is_some()
                || list.on_item_click.is_some()
                || list.on_activate.is_some()
                || list.on_click.is_some()
        }
        NodeKind::Table(table) => {
            table.can_select() || table.can_activate() || table.on_click.is_some()
        }
        NodeKind::Tabs(tabs) => tabs.on_select.is_some() || tabs.on_click.is_some(),
        NodeKind::DraggableTabBar(tabs) => {
            tabs.on_select.is_some()
                || tabs.on_action.is_some()
                || tabs.on_close.is_some()
                || tabs.on_click.is_some()
        }
        // A track scrolls its view; it is not a control of its own.
        NodeKind::Scrollbar(_) => false,
        _ => node.has_on_click() && !click_depends_on_point(node),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::prelude::*;
    use crate::session::OperationHost;

    use super::*;

    struct SemanticRichApp;

    impl Component for SemanticRichApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &()) {}

        fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let mut input = crate::TextInput::new("héllo");
            input.set_cursor(4);
            input.set_anchor(Some(1));

            VStack::new()
                .child(
                    Input::bound(&input)
                        .placeholder("Greeting")
                        .error(Some("Invalid greeting"))
                        .on_change(Callback::new(|_| {})),
                )
                .child(
                    Input::new("secret")
                        .mask(Some('*'))
                        .placeholder("Password")
                        .on_change(Callback::new(|_| {})),
                )
                .child(
                    TextArea::new("line one\nline two")
                        .cursor(13)
                        .anchor(Some(9))
                        .placeholder("Notes")
                        .on_change(Callback::new(|_| {})),
                )
                .child(Hyperlink::new("Docs").href("https://example.com"))
                .child(
                    Slider::new(25.0)
                        .min(0.0)
                        .max(100.0)
                        .step(5.0)
                        .label("Volume")
                        .on_change(Callback::new(|_| {})),
                )
                .child(ProgressBar::new(0.4).label("Sync"))
                .child(Spinner::new().label("Loading"))
                .child(
                    Table::new()
                        .rows([TableRow::new(["Alice", "Admin"])])
                        .header(TableRow::new(["Name", "Role"])),
                )
                .child(
                    Tabs::new()
                        .tabs([Tab::new("One"), Tab::new("Two"), Tab::new("Three")])
                        .selected(1)
                        .on_select(Callback::new(|_| {})),
                )
                .child(Element::from(Text::new("Announcement")).semantic_live(SemanticLive::Polite))
                .into()
        }
    }

    struct Rows;

    impl Component for Rows {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            Splitter::horizontal()
                .focusable(true)
                .child(Spacer::new())
                .child(Spacer::new())
                .key("rows")
                .semantic_name("Preview height")
        }
    }

    #[test]
    fn focused_horizontal_splitter_announces_the_laid_out_rows() {
        let mut app = crate::TestBackend::new_with_viewport(
            Rows,
            Rect {
                x: 0,
                y: 0,
                w: 30,
                h: 11,
            },
        );
        app.render();
        assert!(app.focus_key(&"rows".into()));
        app.send_key(KeyEvent::new(KeyCode::Down, KeyMods::NONE))
            .unwrap();
        let tree = app.semantics();
        let handle = tree.nodes().find(|node| node.focused).unwrap();
        assert_eq!(handle.name.as_deref(), Some("Preview height"));
        assert_eq!(handle.role, SemanticRole::Separator);
        assert!(handle.actions.contains(&SemanticAction::Increment));
        assert_eq!(handle.live, SemanticLive::Polite);
        assert_eq!(
            handle.value.as_ref().and_then(|v| v.text.as_deref()),
            Some("Handle 1 of 1, 6 and 4 rows")
        );
    }

    struct Announcer;

    impl Component for Announcer {
        type Properties = ();
        type State = ();
        type Message = (&'static str, SemanticLive);

        fn create_state(&self, _: &()) {}

        fn update(&mut self, (message, live): Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.announce(message, live);
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            Text::new("body").into()
        }
    }

    /// Finding out what covers each control must not go through all of its siblings.
    #[test]
    fn a_long_list_of_controls_costs_no_more_per_control() {
        struct Rows(usize);
        impl Component for Rows {
            type Message = ();
            type Properties = ();
            type State = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let button = |row: usize| Button::new(row.to_string());
                let row = |row| Element::from(button(row).on_click(Callback::new(|_| ())));
                VStack::new().children((0..self.0).map(row)).into()
            }
        }
        let backend = |rows: usize| {
            let bounds = Rect {
                x: 0,
                y: 0,
                w: 10,
                h: rows as u16,
            };
            let mut backend = crate::TestBackend::new_with_viewport(Rows(rows), bounds);
            backend.render();
            backend
        };
        let (few, many) = (backend(1_000), backend(4_000));
        let time = |backend: &crate::TestBackend<Rows>| {
            let start = web_time::Instant::now();
            std::hint::black_box(backend.semantics());
            start.elapsed()
        };
        // Four times the rows took 13 times as long with a scan. A busy machine can spoil a
        // measurement, so one good one is enough.
        let linear = (0..20).any(|_| time(&many) < time(&few) * 8);
        assert!(linear, "{:?} {:?}", time(&few), time(&many));
    }

    #[test]
    fn an_announcement_is_one_live_status_node_until_replaced_or_withdrawn() {
        let mut backend = crate::TestBackend::new(Announcer);
        backend.render();
        let announcements = |backend: &crate::TestBackend<Announcer>| {
            backend
                .semantics()
                .nodes()
                .filter(|node| node.live != SemanticLive::Off)
                .map(|node| {
                    (
                        node.role,
                        node.name.clone().unwrap(),
                        node.live,
                        node.bounds,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(announcements(&backend), Vec::new());

        let nowhere = Rect::default();
        backend
            .dispatch(("Copy mode", SemanticLive::Polite))
            .unwrap();
        assert_eq!(
            announcements(&backend),
            vec![(
                SemanticRole::Status,
                "Copy mode".into(),
                SemanticLive::Polite,
                nowhere
            )]
        );

        backend
            .dispatch(("Copied 3 lines", SemanticLive::Assertive))
            .unwrap();
        assert_eq!(
            announcements(&backend),
            vec![(
                SemanticRole::Alert,
                "Copied 3 lines".into(),
                SemanticLive::Assertive,
                nowhere
            )]
        );

        backend.dispatch(("", SemanticLive::Off)).unwrap();
        assert_eq!(announcements(&backend), Vec::new());
    }

    #[test]
    fn folded_lines_keep_source_positions_and_only_visible_rows_have_bounds() {
        let view = crate::Mockup::new(|| {
            TextArea::new("abcdefghij\nhidden\ntail\nend")
                .read_only(true)
                .scrollbar(false)
                .folded_lines(std::iter::once(0..2))
                .scroll_offset(0)
                .cursor(18)
                .into()
        });
        let mut backend = crate::TestBackend::new_with_viewport(
            view,
            Rect {
                x: 0,
                y: 0,
                w: 6,
                h: 3,
            },
        );
        backend.render();
        let tree = backend.semantics();
        let text = tree.nodes().find_map(|node| node.text.as_ref()).unwrap();
        assert_eq!(text.caret.unwrap().line, 2);
        assert_eq!(text.lines[0].bounds.unwrap().h, 2);
        assert_eq!(text.lines[1].text, "hidden");
        assert_eq!(text.lines[1].bounds, None);
        assert_eq!(text.lines[2].bounds.unwrap().y, 2);
        assert_eq!(text.lines[3].bounds, None);
    }

    #[test]
    fn semantic_role_overrides_a_control_in_the_snapshot() {
        let mut backend = crate::TestBackend::new(crate::Mockup::new(|| {
            Element::from(
                MouseRegion::new()
                    .child(Text::new("Open"))
                    .on_click(Callback::new(|_| {})),
            )
            .semantic_role(SemanticRole::Button)
            .semantic_name("Open picker")
        }));
        backend.render();
        let tree = backend.semantics();
        let control = tree
            .nodes()
            .find(|node| node.name.as_deref() == Some("Open picker"))
            .expect("custom control");
        assert_eq!(control.role, SemanticRole::Button);
        assert!(control.actions.contains(&SemanticAction::Click));
    }

    #[test]
    fn semantic_hidden_omits_a_subtree_but_keeps_its_paint() {
        let mut backend = crate::TestBackend::new(crate::Mockup::new(|| {
            VStack::new()
                .child(
                    Element::from(VStack::new().child(Text::new("Decoration"))).semantic_hidden(),
                )
                .child(Text::new("Content"))
                .into()
        }));
        backend.render();
        let tree = backend.semantics();
        assert!(
            tree.nodes()
                .any(|node| node.name.as_deref() == Some("Content"))
        );
        assert!(
            !tree
                .nodes()
                .any(|node| node.name.as_deref() == Some("Decoration"))
        );
        assert!(
            backend
                .capture_frame()
                .to_fixed_grid()
                .contains("Decoration")
        );
    }

    #[test]
    fn semantic_tree_exposes_stable_ids_text_ranges_live_and_roles() {
        let mut backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            SemanticRichApp,
            (),
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );
        backend.render();
        let first = backend.semantics();
        backend.render();
        let second = backend.semantics();

        let ids: Vec<SemanticNodeId> = first.nodes().map(|n| n.id).collect();
        let unique: HashSet<_> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "every semantic node ID is unique");
        let second_ids: Vec<SemanticNodeId> = second.nodes().map(|n| n.id).collect();
        assert_eq!(ids, second_ids, "node IDs stay stable across frames");

        let greeting = first
            .nodes()
            .find(|n| n.role == SemanticRole::TextBox && n.name.as_deref() == Some("Greeting"))
            .expect("greeting input");
        assert!(greeting.invalid);
        assert_eq!(greeting.description.as_deref(), Some("Invalid greeting"));
        let g_text = greeting.text.as_ref().expect("input text");
        assert_eq!(g_text.lines[0].text, "héllo");
        assert_eq!(
            g_text.selection_anchor,
            Some(SemanticTextPosition {
                line: 0,
                character: 1
            })
        );
        assert_eq!(
            g_text.caret,
            Some(SemanticTextPosition {
                line: 0,
                character: 3
            })
        );

        let password = first
            .nodes()
            .find(|n| n.role == SemanticRole::TextBox && n.name.as_deref() == Some("Password"))
            .expect("password input");
        let p_text = password.text.as_ref().expect("password text");
        assert!(p_text.masked);
        assert_eq!(p_text.lines[0].text, "******");

        let notes = first
            .nodes()
            .find(|n| n.role == SemanticRole::TextArea)
            .expect("text area");
        assert_eq!(notes.name.as_deref(), Some("Notes"));
        let n_text = notes.text.as_ref().expect("text area text");
        assert_eq!(n_text.lines.len(), 2);
        assert_eq!(n_text.lines[0].text, "line one");
        assert_eq!(n_text.lines[1].text, "line two");
        assert_eq!(
            n_text.selection_anchor,
            Some(SemanticTextPosition {
                line: 1,
                character: 0
            })
        );
        assert_eq!(
            n_text.caret,
            Some(SemanticTextPosition {
                line: 1,
                character: 4
            })
        );

        assert!(
            first
                .nodes()
                .any(|n| n.role == SemanticRole::Link && n.name.as_deref() == Some("Docs"))
        );

        let slider = first
            .nodes()
            .find(|n| n.role == SemanticRole::Slider)
            .expect("slider");
        assert_eq!(
            slider.range,
            Some(SemanticRange::new(Some(25.0), 0.0, 100.0, Some(5.0)))
        );
        assert!(slider.actions.contains(&SemanticAction::Increment));
        assert!(slider.actions.contains(&SemanticAction::Decrement));

        let progress = first
            .nodes()
            .find(|n| n.role == SemanticRole::ProgressBar)
            .expect("progress");
        assert_eq!(progress.name.as_deref(), Some("Sync"));
        assert_eq!(progress.range.and_then(|r| r.value), Some(0.4));

        let spinner = first
            .nodes()
            .find(|n| n.role == SemanticRole::Status && n.busy)
            .expect("spinner");
        assert_eq!(spinner.name.as_deref(), Some("Loading"));
        assert_eq!(spinner.live, SemanticLive::Polite);

        let headers: Vec<_> = first
            .nodes()
            .filter(|n| n.role == SemanticRole::ColumnHeader)
            .filter_map(|n| n.name.as_deref())
            .collect();
        assert_eq!(headers, vec!["Name", "Role"]);

        let tabs: Vec<_> = first
            .nodes()
            .filter(|n| n.role == SemanticRole::Tab)
            .collect();
        assert_eq!(tabs.len(), 3);
        assert!(tabs[0].bounds.w < 10, "tab bounds use actual label width");
        assert!(tabs[1].bounds.x > tabs[0].bounds.x);

        let live_text = first
            .nodes()
            .find(|n| n.name.as_deref() == Some("Announcement"))
            .expect("live text");
        assert_eq!(live_text.live, SemanticLive::Polite);
    }

    #[cfg(feature = "terminal")]
    #[test]
    fn terminal_semantic_text_exposes_lines_cursor_and_selection() {
        struct TermApp {
            scale: f32,
            screen: std::rc::Rc<std::cell::RefCell<crate::TerminalScreen>>,
            selection: Option<crate::TerminalSelection>,
        }

        impl Component for TermApp {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &()) {}

            fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                Terminal::new()
                    .screen(self.screen.clone())
                    .selection(self.selection)
                    .selection_style(crate::Style::new().bg(crate::Color::Blue))
                    .scale(self.scale)
                    .into()
            }
        }

        let screen = std::rc::Rc::new(std::cell::RefCell::new(crate::TerminalScreen::new(
            4, 40, 100,
        )));
        screen
            .borrow_mut()
            .process_bytes(b"\x1b]0;shell\x07hello world\r\n$ ");
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 4,
        };

        // Without selection: exposes cursor and preserves trailing space up to cursor.
        let mut cursor_backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            TermApp {
                scale: 1.0,
                screen: screen.clone(),
                selection: None,
            },
            (),
            viewport,
        );
        cursor_backend.render();
        let cursor_tree = cursor_backend.semantics();
        let term = cursor_tree
            .nodes()
            .find(|n| n.role == SemanticRole::Terminal)
            .expect("terminal node");
        assert_eq!(term.name.as_deref(), Some("shell"));
        let text = term.text.as_ref().expect("terminal text");
        assert_eq!(text.lines[0].text, "hello world");
        assert_eq!(text.lines[1].text, "$ ");
        assert_eq!(
            text.caret,
            Some(SemanticTextPosition {
                line: 1,
                character: 2
            })
        );
        assert_eq!(text.selection_anchor, text.caret);

        // With selection: exposes anchor and focus positions.
        let sel = crate::TerminalSelection {
            anchor: crate::TerminalPos { line: 0, col: 0 },
            cursor: crate::TerminalPos { line: 0, col: 5 },
        };
        let mut sel_backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            TermApp {
                scale: 1.0,
                screen,
                selection: Some(sel),
            },
            (),
            viewport,
        );
        sel_backend.render();
        let sel_tree = sel_backend.semantics();
        let term = sel_tree
            .nodes()
            .find(|n| n.role == SemanticRole::Terminal)
            .expect("terminal node");
        let text = term.text.as_ref().expect("terminal text");
        assert_eq!(text.lines[0].text, "hello world");
        assert_eq!(text.lines[1].text, "$");
        assert_eq!(
            text.selection_anchor,
            Some(SemanticTextPosition {
                line: 0,
                character: 0
            })
        );
        assert_eq!(
            text.caret,
            Some(SemanticTextPosition {
                line: 0,
                character: 5
            })
        );

        let highlighted = |backend: &crate::TestBackend<TermApp>| {
            backend.capture_frame().cell(0, 0).bg == crate::Color::Blue
        };
        assert!(highlighted(&sel_backend));
        sel_backend.component_mut().scale = 0.5;
        sel_backend.render();
        assert!(!highlighted(&sel_backend));
        let tree = sel_backend.semantics();
        let term = tree
            .nodes()
            .find(|n| n.role == SemanticRole::Terminal)
            .expect("terminal preview");
        assert!(!term.enabled);
        assert!(term.actions.is_empty());
        let text = term.text.as_ref().expect("preview text");
        assert_eq!(text.lines[0].text, "hello world");
        assert_eq!(text.selection_anchor, None);
        assert_eq!(text.caret, None);
        sel_backend.component_mut().scale = 1.0;
        sel_backend.render();
        assert!(highlighted(&sel_backend));
    }

    #[cfg(feature = "image")]
    #[test]
    fn image_alt_names_and_explicit_names_survive_decode_failure() {
        use crate::prelude::*;
        let mut backend = crate::TestBackend::new(Mockup::new(|| {
            let image = || {
                Image::from_bytes(&b"bad"[..])
                    .width(Length::Px(15))
                    .height(Length::Px(2))
            };
            VStack::new()
                .child(image().alt("山"))
                .child(Element::from(image().alt("logo")).semantic_name("Project"))
                .child(image())
                .into()
        }));
        backend.render();
        let tree = backend.semantics();
        let names = tree
            .nodes()
            .filter(|n| n.role == SemanticRole::Image)
            .map(|n| n.name.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(names, [Some("山"), Some("Project"), None]);
    }

    #[test]
    fn canvas_is_group_while_ascii_canvas_stays_image() {
        use crate::prelude::*;

        struct CanvasApp;
        impl Component for CanvasApp {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, (): &()) {}

            fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                Canvas::new()
                    .child_at(
                        Rect {
                            x: 0,
                            y: 0,
                            w: 20,
                            h: 1,
                        },
                        Button::new("Inside Canvas"),
                    )
                    .child_at(
                        Rect {
                            x: 0,
                            y: 2,
                            w: 10,
                            h: 3,
                        },
                        AsciiCanvas::new(["###", "# #", "###"]),
                    )
                    .into()
            }
        }

        let mut backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            CanvasApp,
            (),
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 10,
            },
        );
        backend.render();
        let tree = backend.semantics();

        let root_canvas = tree.root.children.first().expect("canvas root");
        assert_eq!(root_canvas.role, SemanticRole::Group);
        assert!(
            tree.nodes()
                .any(|n| n.role == SemanticRole::Button
                    && n.name.as_deref() == Some("Inside Canvas"))
        );
        assert!(
            tree.nodes().any(|n| n.role == SemanticRole::Image),
            "AsciiCanvas should remain SemanticRole::Image"
        );
    }

    #[test]
    fn draggable_tab_bar_semantic_names_include_position_label() {
        use crate::prelude::*;

        struct TabBarApp;
        impl Component for TabBarApp {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, (): &()) {}

            fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                DraggableTabBar::new()
                    .tabs([DraggableTab::new("dev"), DraggableTab::new("ops")])
                    .selected(1)
                    .position_label(|slot, base| format!("{}:{base}", slot + 1).into())
                    .into()
            }
        }

        let mut backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            TabBarApp,
            (),
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 3,
            },
        );
        backend.render();
        let tree = backend.semantics();

        let tabs: Vec<(&str, Option<bool>)> = tree
            .nodes()
            .filter(|n| n.role == SemanticRole::Tab)
            .map(|n| (n.name.as_deref().unwrap_or(""), n.selected))
            .collect();
        assert_eq!(tabs, vec![("1:dev", Some(false)), ("2:ops", Some(true))]);

        // Also verify pending_swap drag preview renumbers slot labels and selected index.
        let bar_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::TabList)
            .and_then(|n| n.runtime_node)
            .expect("tab bar node");
        let mut swapped_tree = backend.runner.core.tree.clone();
        if let NodeKind::DraggableTabBar(bar) = &mut swapped_tree.node_mut(bar_id).kind {
            bar.pending_swap = Some((1, 0));
        }
        let preview = project_semantic_tree(
            &swapped_tree,
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 3,
            },
            None,
            2,
            None,
        );
        let preview_tabs: Vec<(&str, Option<bool>)> = preview
            .nodes()
            .filter(|n| n.role == SemanticRole::Tab)
            .map(|n| (n.name.as_deref().unwrap_or(""), n.selected))
            .collect();
        assert_eq!(
            preview_tabs,
            vec![("1:ops", Some(true)), ("2:dev", Some(false))]
        );
    }

    #[test]
    fn document_view_exposes_lines_wrap_and_selection() {
        use crate::prelude::*;

        struct DocApp;
        impl Component for DocApp {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, (): &()) {}

            fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                DocumentView::new("alpha beta gamma\nsecond line")
                    .wrap(true)
                    .line_numbers(false)
                    .border(false)
                    .width(Length::Px(12))
                    .height(Length::Px(5))
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 5,
        };
        let mut backend =
            crate::TestBackend::new_with_app_and_viewport(App::new(), DocApp, (), viewport);
        backend.render();
        let tree = backend.semantics();

        let doc = tree
            .nodes()
            .find(|n| n.role == SemanticRole::ScrollView)
            .expect("document view node");
        assert!(doc.read_only);
        let text = doc.text.as_ref().expect("document view semantic text");
        assert!(text.read_only);
        assert!(text.multiline);
        assert_eq!(text.caret, None);
        assert_eq!(text.selection_anchor, None);
        assert!(
            text.lines.len() >= 3,
            "wrapped first line + second line: {:?}",
            text.lines
        );
        assert!(
            text.lines.iter().any(|line| line.text.contains("alpha")),
            "lines: {:?}",
            text.lines
        );
        assert!(
            text.lines.iter().any(|line| line.text == "second line"),
            "lines: {:?}",
            text.lines
        );

        // Verify selection byte offsets in visual_cache.flat_text project to caret & anchor.
        let doc_id = doc.runtime_node.expect("runtime node");
        let mut selected_tree = backend.runner.core.tree.clone();
        let (anchor, cursor) =
            if let NodeKind::DocumentView(dv) = &mut selected_tree.node_mut(doc_id).kind {
                let start = dv
                    .visual_cache
                    .flat_text
                    .find("second")
                    .expect("second in flat_text");
                let end = start + "second".len();
                dv.selection_anchor = Some(start);
                dv.selection_cursor = end;
                (start, end)
            } else {
                panic!("expected DocumentView node");
            };
        assert!(cursor > anchor);

        let selected_sem = project_semantic_tree(&selected_tree, viewport, None, 2, None);
        let selected_doc = selected_sem
            .nodes()
            .find(|n| n.role == SemanticRole::ScrollView)
            .expect("selected doc");
        let selected_text = selected_doc.text.as_ref().expect("selected doc text");
        let second_line_idx = selected_text
            .lines
            .iter()
            .position(|l| l.text == "second line")
            .expect("second line index");
        assert_eq!(
            selected_text.selection_anchor,
            Some(SemanticTextPosition {
                line: second_line_idx,
                character: 0
            })
        );
        assert_eq!(
            selected_text.caret,
            Some(SemanticTextPosition {
                line: second_line_idx,
                character: 6
            })
        );
    }

    #[test]
    fn context_menu_exposes_menu_and_menu_items() {
        use crate::prelude::*;

        struct MenuApp;
        impl Component for MenuApp {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, (): &()) {}

            fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                ContextMenu::new(Text::new("Trigger"))
                    .open(true)
                    .anchor(Some((0, 0)))
                    .entries([
                        ContextMenuEntry::header("Pane"),
                        ContextMenuEntry::action("copy", "Copy").detail("Ctrl+C"),
                        ContextMenuEntry::action("wrap", "Word wrap").checked(true),
                        ContextMenuEntry::action("paste", "Paste").disabled(true),
                        ContextMenuEntry::separator(),
                        ContextMenuEntry::submenu(
                            "move",
                            "Move to",
                            [ContextMenuEntry::action("w1", "Workspace 1")],
                        ),
                    ])
                    .into()
            }
        }

        let mut backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            MenuApp,
            (),
            Rect {
                x: 0,
                y: 0,
                w: 50,
                h: 20,
            },
        );
        backend.render();
        let tree = backend.semantics();

        let menu = tree
            .nodes()
            .find(|n| n.role == SemanticRole::Menu)
            .expect("menu node");
        assert!(
            menu.children
                .iter()
                .any(|n| n.role == SemanticRole::Heading && n.name.as_deref() == Some("Pane")),
            "header child: {:?}",
            menu.children
        );
        let copy = menu
            .children
            .iter()
            .find(|n| n.role == SemanticRole::MenuItem && n.name.as_deref() == Some("Copy"))
            .expect("Copy menu item");
        assert_eq!(copy.description.as_deref(), Some("Ctrl+C"));
        assert_eq!(copy.selected, Some(true));
        assert!(copy.enabled);

        let wrap = menu
            .children
            .iter()
            .find(|n| n.role == SemanticRole::MenuItem && n.name.as_deref() == Some("Word wrap"))
            .expect("Word wrap menu item");
        assert_eq!(wrap.checked, Some(SemanticChecked::True));

        let paste = menu
            .children
            .iter()
            .find(|n| n.role == SemanticRole::MenuItem && n.name.as_deref() == Some("Paste"))
            .expect("Paste menu item");
        assert!(!paste.enabled);

        assert!(
            menu.children
                .iter()
                .any(|n| n.role == SemanticRole::Separator)
        );

        let submenu = menu
            .children
            .iter()
            .find(|n| n.role == SemanticRole::MenuItem && n.name.as_deref() == Some("Move to"))
            .expect("Move to submenu item");
        assert_eq!(submenu.expanded, Some(false));
    }

    #[test]
    fn tree_and_file_tree_expose_tree_items_with_expanded_and_level() {
        use crate::prelude::*;
        use crate::{FileTree, FileTreeDirectoryListing, FileTreeEntry, FileTreeEntrySource};

        struct TreeApp;
        impl Component for TreeApp {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, (): &()) {}

            fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                let plain = Tree::forest([
                    TreeNode::new("src")
                        .expanded(true)
                        .child(TreeNode::new("lib.rs")),
                    TreeNode::new("tests")
                        .expanded(false)
                        .child(TreeNode::new("it.rs")),
                ])
                .height(Length::Px(5));

                let composed = Tree::forest([TreeNode::new(
                    ListItem::new("Session A").content(Text::new("Session A")),
                )
                .expanded(true)
                .child(TreeNode::new(
                    ListItem::new("Pane 1").content(Text::new("Pane 1")),
                ))])
                .height(Length::Px(4));

                let files = FileTree::new("/repo")
                    .entry_source(FileTreeEntrySource::provided([
                        FileTreeDirectoryListing::new(
                            ".",
                            [
                                FileTreeEntry::directory("crates"),
                                FileTreeEntry::file("Cargo.toml"),
                            ],
                        ),
                        FileTreeDirectoryListing::new("crates", [FileTreeEntry::file("main.rs")]),
                    ]))
                    .height(Length::Px(6));

                VStack::new()
                    .child(plain)
                    .child(composed)
                    .child(files)
                    .into()
            }
        }

        let mut backend = crate::TestBackend::new_with_app_and_viewport(
            App::new(),
            TreeApp,
            (),
            Rect {
                x: 0,
                y: 0,
                w: 50,
                h: 20,
            },
        );
        backend.render();
        let tree = backend.semantics();

        let tree_items: Vec<(&str, Option<bool>, Option<usize>)> = tree
            .nodes()
            .filter(|n| n.role == SemanticRole::TreeItem)
            .map(|n| (n.name.as_deref().unwrap_or(""), n.expanded, n.level))
            .collect();

        // Plain Tree: src (expanded, L1), lib.rs (leaf, L2), tests (collapsed, L1).
        assert!(
            tree_items.contains(&("src", Some(true), Some(1))),
            "plain expanded branch missing: {tree_items:?}"
        );
        assert!(
            tree_items.contains(&("lib.rs", None, Some(2))),
            "plain leaf child missing: {tree_items:?}"
        );
        assert!(
            tree_items.contains(&("tests", Some(false), Some(1))),
            "plain collapsed branch missing: {tree_items:?}"
        );

        // Composed Tree: Session A (expanded, L1), Pane 1 (leaf, L2).
        assert!(
            tree_items.contains(&("Session A", Some(true), Some(1))),
            "composed branch missing: {tree_items:?}"
        );
        assert!(
            tree_items.contains(&("Pane 1", None, Some(2))),
            "composed leaf missing: {tree_items:?}"
        );

        // FileTree: repo root / crates directory / Cargo.toml expose TreeItem + expanded + level.
        assert!(
            tree_items
                .iter()
                .any(|(name, exp, lvl)| name.contains("crates")
                    && *exp == Some(false)
                    && lvl.is_some()),
            "FileTree directory missing TreeItem/expanded/level: {tree_items:?}"
        );
        assert!(
            tree_items
                .iter()
                .any(|(name, exp, lvl)| name.contains("Cargo.toml")
                    && exp.is_none()
                    && lvl.is_some()),
            "FileTree file missing TreeItem/level: {tree_items:?}"
        );
    }
}
