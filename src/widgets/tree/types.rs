//! Tree widget types.

use crate::callback::{Callback, KeyHandler};
use crate::core::element::Element;
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use crate::style::{Length, Style, StyleSlot};
use crate::utils::gradient::ColorGradient;
use crate::widgets::ScrollKeymap;
use crate::widgets::list::ElementSlot;
use crate::widgets::{FocusAccordion, ListItem};
use std::rc::Rc;
use std::sync::Arc;

/// A path to a tree node (index-based).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TreePath(pub(crate) Arc<[usize]>);

impl TreePath {
    /// Access the path segments.
    pub fn segments(&self) -> &[usize] {
        &self.0
    }
}

impl From<Vec<usize>> for TreePath {
    fn from(value: Vec<usize>) -> Self {
        Self(value.into())
    }
}

impl AsRef<[usize]> for TreePath {
    fn as_ref(&self) -> &[usize] {
        &self.0
    }
}

/// Tree selection event.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TreeEvent {
    /// Application identity of the node, if supplied.
    pub id: Option<crate::ItemId>,
    /// Visible row index.
    pub index: usize,
    /// Path to the selected node.
    pub path: TreePath,
}

/// Tree expand/collapse event.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TreeToggleEvent {
    /// Application identity of the node, if supplied.
    pub id: Option<crate::ItemId>,
    /// Visible row index.
    pub index: usize,
    /// Path to the toggled node.
    pub path: TreePath,
    /// New expanded state.
    pub expanded: bool,
}

/// Keyboard shortcuts for tree navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TreeKeymap(u8);

impl TreeKeymap {
    /// Disable key handling.
    pub const NONE: Self = Self(0);
    /// Arrow keys (Left/Right).
    pub const ARROWS: Self = Self(1 << 0);
    /// Vim-style h/l.
    pub const VIM: Self = Self(1 << 1);
    /// Toggle with Space.
    pub const TOGGLE: Self = Self(1 << 2);
    /// Default key set.
    pub const DEFAULT: Self = Self(Self::ARROWS.0 | Self::VIM.0 | Self::TOGGLE.0);

    /// Check if this keymap includes another set.
    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl std::ops::BitOr for TreeKeymap {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for TreeKeymap {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::BitAnd for TreeKeymap {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl std::ops::BitAndAssign for TreeKeymap {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl std::ops::Not for TreeKeymap {
    type Output = Self;

    fn not(self) -> Self {
        Self(!self.0)
    }
}

impl Default for TreeKeymap {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeAction {
    Expand,
    Collapse,
    Toggle,
}

pub(crate) fn tree_action_from_key(key: &KeyEvent, keymap: TreeKeymap) -> Option<TreeAction> {
    if key.mods != KeyMods::NONE {
        return None;
    }
    match key.code {
        KeyCode::Left if keymap.contains(TreeKeymap::ARROWS) => Some(TreeAction::Collapse),
        KeyCode::Right if keymap.contains(TreeKeymap::ARROWS) => Some(TreeAction::Expand),
        KeyCode::Char('h') if keymap.contains(TreeKeymap::VIM) => Some(TreeAction::Collapse),
        KeyCode::Char('l') if keymap.contains(TreeKeymap::VIM) => Some(TreeAction::Expand),
        KeyCode::Char(' ') if keymap.contains(TreeKeymap::TOGGLE) => Some(TreeAction::Toggle),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, mods: KeyMods) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn tree_navigation_ignores_modified_keys() {
        let keymap = TreeKeymap::DEFAULT;
        assert_eq!(
            tree_action_from_key(&key(KeyCode::Left, KeyMods::NONE), keymap),
            Some(TreeAction::Collapse)
        );
        assert_eq!(
            tree_action_from_key(
                &key(
                    KeyCode::Left,
                    KeyMods {
                        ctrl: true,
                        ..KeyMods::NONE
                    }
                ),
                keymap
            ),
            None
        );
    }
}

/// Pointer entering or leaving a tree row, including non-selectable rows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TreeHoverEvent {
    /// Application identity of the node, if supplied.
    pub id: Option<crate::ItemId>,
    /// Visible row index.
    pub index: usize,
    /// Index path to the row.
    pub path: TreePath,
    /// Whether the pointer is within the row or an interactive descendant.
    pub hovered: bool,
}

/// Whether a tree node infers collapsibility, reserves it for lazy children, or stays open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TreeExpansionMode {
    /// Nodes with children are collapsible; empty nodes are leaves.
    #[default]
    Auto,
    /// Allow expansion and collapse even before children are loaded.
    Collapsible,
    /// Always show children, without an arrow or collapse actions. The row keeps its arrow column,
    /// as a leaf does, so it lines up with its siblings; pair it with
    /// [`TreeNode::show_arrow`]`(false)` for a section heading.
    AlwaysOpen,
}

/// What a node or a set of nodes contains, including closed descendants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NodeFacts {
    /// Some node was built with [`TreeNode::expanded`].
    pub expanded: bool,
    /// Some node needs composed rows.
    pub content: bool,
    pub icon: bool,
    pub ids: bool,
}

impl NodeFacts {
    fn or(self, other: Self) -> Self {
        Self {
            expanded: self.expanded | other.expanded,
            content: self.content | other.content,
            icon: self.icon | other.icon,
            ids: self.ids | other.ids,
        }
    }
}

/// The children of a node, shared by every clone of it.
#[derive(Clone, Debug, Default)]
pub(crate) struct TreeBranchNodes(Option<Rc<(NodeFacts, Vec<TreeNode>)>>);

impl TreeBranchNodes {
    pub fn facts(&self) -> NodeFacts {
        self.0
            .as_ref()
            .map_or_else(NodeFacts::default, |shared| shared.0)
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    fn push(&mut self, node: TreeNode) {
        let shared = Rc::make_mut(self.0.get_or_insert_default());
        shared.0 = shared.0.or(node.facts());
        shared.1.push(node);
    }
}

fn facts_of(nodes: &[TreeNode]) -> NodeFacts {
    nodes
        .iter()
        .fold(NodeFacts::default(), |facts, node| facts.or(node.facts()))
}

impl FromIterator<TreeNode> for TreeBranchNodes {
    fn from_iter<I: IntoIterator<Item = TreeNode>>(nodes: I) -> Self {
        let nodes: Vec<_> = nodes.into_iter().collect();
        Self((!nodes.is_empty()).then(|| Rc::new((facts_of(&nodes), nodes))))
    }
}

impl std::ops::Deref for TreeBranchNodes {
    type Target = [TreeNode];

    fn deref(&self) -> &[TreeNode] {
        self.0.as_ref().map_or(&[], |shared| &shared.1)
    }
}

impl PartialEq for TreeBranchNodes {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other) || **self == **other
    }
}

impl Eq for TreeBranchNodes {}

/// A node in a tree.
///
/// Clones share their children. Keep built branches in application state and pass clones to
/// [`TreeNode::children`], so an update costs what changed instead of the whole tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub(crate) item: ListItem,
    pub(crate) leading: Option<ElementSlot>,
    pub(crate) icon: Option<ElementSlot>,
    pub(crate) arrow_style: Option<Style>,
    pub(crate) show_arrow: bool,
    pub(crate) gap_before: u16,
    pub(crate) children: TreeBranchNodes,
    pub(crate) expanded: bool,
    pub(crate) expansion_mode: TreeExpansionMode,
}

impl TreeNode {
    /// Create a new tree node.
    pub fn new(item: impl Into<ListItem>) -> Self {
        Self {
            item: item.into(),
            leading: None,
            icon: None,
            arrow_style: None,
            show_arrow: true,
            gap_before: 0,
            children: TreeBranchNodes::default(),
            expanded: false,
            expansion_mode: TreeExpansionMode::Auto,
        }
    }

    /// Keep this row's arrow column (default true). Disable for a section heading: its label
    /// starts where siblings' arrows would, and its children hang beneath its label.
    pub fn show_arrow(mut self, show: bool) -> Self {
        self.show_arrow = show;
        self
    }

    /// Blank lines before this node when it is a top-level node, setting its group apart from the
    /// rows above it. The space sits between rows: it takes no hover, selection, or index. Ignored
    /// on the first row, and below the top level, where it would break the guides.
    pub fn gap_before(mut self, lines: u16) -> Self {
        self.gap_before = lines;
        self
    }

    /// Supply composed row content, as [`ListItem::content`] does for a list row. The tree
    /// still owns guides, arrows, and navigation.
    pub fn content(mut self, content: impl Into<Element>) -> Self {
        self.item = self.item.content(content);
        self
    }

    /// A visual column before the tree guides, such as an active-row marker.
    pub fn leading(mut self, content: impl Into<Element>) -> Self {
        self.leading = Some(ElementSlot::new(content));
        self
    }

    /// The row's icon, such as a status glyph or a spinner, in the tree's icon column after the
    /// arrow column and content gap. The column is [`Tree::icon_width`](crate::widgets::Tree::icon_width)
    /// cells wide and clips the element. Setting an icon renders the tree with composed rows.
    pub fn icon(mut self, icon: impl Into<Element>) -> Self {
        self.icon = Some(ElementSlot::new(icon));
        self
    }

    /// Style for this row's arrow, in place of the tree's
    /// [`arrow_style`](crate::widgets::Tree::arrow_style). Useful for a collapsed row that tints
    /// its arrow with the state of the rows it hides.
    pub fn arrow_style(mut self, style: Style) -> Self {
        self.arrow_style = Some(style);
        self
    }

    /// Base style for the entire composed row, including its tree prefix.
    pub fn row_style(mut self, style: Style) -> Self {
        self.item.style = style;
        self
    }

    /// Append a render-time visual post-processing effect to this tree row.
    pub fn effect(mut self, effect: crate::style::VisualEffect) -> Self {
        self.item = self.item.effect(effect);
        self
    }

    /// Append a user-defined per-cell visual effect to this tree row.
    ///
    /// Backdrop capture follows [`ListItem::custom_effect`](crate::widgets::ListItem::custom_effect):
    /// only rows rendered through a composed list receive a pre-paint backdrop.
    pub fn custom_effect(mut self, effect: impl crate::style::CellEffect) -> Self {
        self.item = self.item.custom_effect(effect);
        self
    }

    /// Append visual effects to this tree row from an iterator.
    pub fn effects<I>(mut self, effects: I) -> Self
    where
        I: IntoIterator<Item = crate::style::VisualEffect>,
    {
        self.item = self.item.effects(effects);
        self
    }

    /// Height of composed content in terminal rows, including its detail lines. Default 1.
    ///
    /// `0` collapses the row while keeping its content mounted; see
    /// [`ListItem::content_height`](crate::widgets::ListItem::content_height).
    pub fn content_height(mut self, height: u16) -> Self {
        self.item = self.item.content_height(height);
        self
    }

    /// Stable application identity across moves, distinct from the reconciliation key.
    pub fn id(mut self, id: impl Into<crate::ItemId>) -> Self {
        self.item = self.item.id(id);
        self
    }

    /// Keep a row visible but unavailable for selection, activation and toggling.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.item = self.item.disabled(disabled);
        self
    }

    /// Stable reconciliation identity for composed content, independent of its index path.
    pub fn key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.item = self.item.key(key);
        self
    }

    /// Add a child node.
    pub fn child(mut self, child: TreeNode) -> Self {
        self.children.push(child);
        self
    }

    /// Replace all children, discarding anything already added with
    /// [`child`](Self::child). Call `child` repeatedly to append instead.
    pub fn children(mut self, children: impl IntoIterator<Item = TreeNode>) -> Self {
        self.children = children.into_iter().collect();
        self
    }

    /// Set expanded state (initial).
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    /// Choose expansion behavior (default [`TreeExpansionMode::Auto`]).
    /// [`TreeExpansionMode::AlwaysOpen`] ignores [`Self::expanded`] and draws no arrow.
    pub fn expansion_mode(mut self, mode: TreeExpansionMode) -> Self {
        self.expansion_mode = mode;
        self
    }

    pub(crate) fn facts(&self) -> NodeFacts {
        self.children.facts().or(NodeFacts {
            expanded: self.expanded,
            content: self.item.content.is_some() || self.leading.is_some() || self.icon.is_some(),
            icon: self.icon.is_some(),
            ids: self.item.id.is_some(),
        })
    }

    /// This tree with the matching IDs disabled, or `None` if nothing changes. Branches without
    /// a match stay shared.
    pub(crate) fn disable(&self, matches: &dyn Fn(&crate::ItemId) -> bool) -> Option<Self> {
        if !self.facts().ids {
            return None;
        }
        // Most branches have no match, so copy one only from its first match on.
        let mut children: Option<Vec<Self>> = None;
        for (index, node) in self.children.iter().enumerate() {
            let changed = node.disable(matches);
            if children.is_none() && changed.is_some() {
                children = Some(self.children[..index].to_vec());
            }
            if let Some(children) = &mut children {
                children.push(changed.unwrap_or_else(|| node.clone()));
            }
        }
        let hit = !self.item.disabled && self.item.id.as_ref().is_some_and(matches);
        if !hit && children.is_none() {
            return None;
        }
        let mut out = self.clone();
        out.item.disabled |= hit;
        if let Some(children) = children {
            out.children = children.into_iter().collect();
        }
        Some(out)
    }

    /// Whether both nodes draw the same row when they are equally open.
    pub(crate) fn same_row(&self, other: &Self) -> bool {
        self.item == other.item
            && self.leading == other.leading
            && self.icon == other.icon
            && self.arrow_style == other.arrow_style
            && self.show_arrow == other.show_arrow
            && self.gap_before == other.gap_before
            && self.expansion_mode == other.expansion_mode
            && self.children.is_empty() == other.children.is_empty()
    }

    pub(crate) fn is_collapsible(&self) -> bool {
        match self.expansion_mode {
            TreeExpansionMode::Auto => !self.children.is_empty(),
            TreeExpansionMode::Collapsible => true,
            TreeExpansionMode::AlwaysOpen => false,
        }
    }
}

/// Style of indentation guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IndentStyle {
    /// No guides; indentation still reserves its configured width.
    #[default]
    None,
    /// Vertical lines (│), including the last sibling.
    Line,
    /// Vertical lines with a square cap (└) on the last sibling.
    LineCapped,
    /// Vertical lines with a rounded cap (╰) on the last sibling.
    LineCappedRounded,
    /// Branch connectors (├, └), filled horizontally to the indentation width.
    Branch,
    /// Branch connectors with rounded terminal elbows (├, ╰).
    BranchRounded,
}

/// What a tree row offers when dragged out of the app; see [`Tree::host_drag`](super::Tree::host_drag).
#[derive(Clone)]
pub(crate) struct TreeHostDrag(pub(crate) std::rc::Rc<TreeOffer>);

pub(crate) type TreeOffer = dyn Fn(&TreeEvent) -> Option<crate::dnd::HostDrag>;

impl PartialEq for TreeHostDrag {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl TreeHostDrag {
    /// The offer of the row `index` at `path`.
    pub(crate) fn offer(&self, event: &TreeEvent) -> Option<crate::dnd::HostDrag> {
        (self.0)(event)
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct TreeProps {
    pub root: TreeNode,
    pub forest: bool,
    pub item_hover_effect: Option<crate::style::VisualEffect>,
    pub controlled_expansion: bool,
    pub toggle_on_activate: bool,
    pub on_hover: Option<Callback<TreeHoverEvent>>,
    pub on_pointer_move: Option<Callback<TreeEvent>>,
    pub on_viewport_change: Option<Callback<crate::widgets::ScrollViewportEvent>>,
    pub selected: Option<Option<usize>>,
    pub selected_id: Option<Option<crate::ItemId>>,
    pub force_scroll_to_selected: bool,
    pub gap: u16,
    pub indent: u16,
    pub content_gap: u16,
    pub show_arrows: bool,
    pub expanded_arrow: Arc<str>,
    pub collapsed_arrow: Arc<str>,
    pub leaf_arrow: Option<Arc<str>>,
    pub arrow_style: Style,
    pub show_icons: bool,
    pub icon_width: u16,
    pub icon_gap: u16,
    pub width: Length,
    pub height: Length,
    pub style: Style,
    pub hover_style: StyleSlot,
    pub item_hover_style: StyleSlot,
    pub selection_style: StyleSlot,
    pub unfocused_selection_style: StyleSlot,
    pub selection_symbol: Option<Arc<str>>,
    pub selection_symbol_style: Option<Style>,
    pub unfocused_selection_symbol_style: Option<Style>,
    pub scrollbar: bool,
    pub scrollbar_config: crate::style::ScrollbarConfig,
    pub scroll_keys: ScrollKeymap,
    pub scroll_wheel: bool,
    pub show_scroll_indicators: bool,
    pub scroll_indicator_style: Style,
    pub empty_text: Option<Arc<str>>,
    pub empty_text_style: Style,
    pub activate_on_click: bool,
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub on_select: Option<Callback<TreeEvent>>,
    pub on_activate: Option<Callback<TreeEvent>>,
    pub on_ctrl_activate: Option<Callback<TreeEvent>>,
    pub host_drag: Option<TreeHostDrag>,
    pub on_context_menu: Option<Callback<(TreeEvent, crate::core::event::MouseEvent)>>,
    pub on_toggle: Option<Callback<TreeToggleEvent>>,
    pub keymap: TreeKeymap,
    pub focus_policy: Option<FocusAccordion>,
    pub focus_key: Option<Arc<str>>,
    pub indent_style: IndentStyle,
    pub indent_guide_style: Style,
    pub indent_gradient: Option<ColorGradient>,
    pub selection_full_width: bool,
    pub unselected_symbol: Option<Arc<str>>,
    pub key_interceptor: Option<KeyHandler>,
    pub indent_guide_start_depth: usize,
}
