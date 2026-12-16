//! Tree widget.

mod component;
mod guides;
mod types;

pub(crate) use component::*;
pub use guides::{TreeBranch, TreeGuides};
pub use types::*;

use crate::callback::Callback;
use crate::core::element::Element;
use crate::style::{Length, ScrollbarConfig, Style, StyleSlot};
use crate::utils::gradient::ColorGradient;
use crate::widgets::FocusAccordion;
use crate::widgets::ScrollKeymap;
use std::sync::Arc;

/// A hierarchical tree view.
#[derive(Clone)]
pub struct Tree {
    props: TreeProps,
}

impl Tree {
    /// Create a new tree with the given root node.
    pub fn new(root: TreeNode) -> Self {
        Self {
            props: TreeProps {
                root,
                forest: false,
                item_hover_effect: None,
                controlled_expansion: false,
                toggle_on_activate: true,
                on_hover: None,
                on_pointer_move: None,
                on_viewport_change: None,
                selected: None,
                selected_id: None,
                force_scroll_to_selected: false,
                gap: 0,
                indent: 2,
                content_gap: 1,
                show_arrows: true,
                expanded_arrow: "▼".into(),
                collapsed_arrow: "▶".into(),
                leaf_arrow: None,
                arrow_style: Style::default(),
                show_icons: true,
                icon_width: 1,
                icon_gap: 1,
                width: Length::Flex(1),
                height: Length::Flex(1),
                style: Style::default(),
                hover_style: StyleSlot::Inherit,
                item_hover_style: StyleSlot::Inherit,
                selection_style: StyleSlot::Inherit,
                unfocused_selection_style: StyleSlot::Inherit,
                selection_symbol: None,
                selection_symbol_style: None,
                unfocused_selection_symbol_style: None,
                scrollbar: false,
                scrollbar_config: ScrollbarConfig::default(),
                scroll_keys: ScrollKeymap::default(),
                scroll_wheel: true,
                show_scroll_indicators: false,
                scroll_indicator_style: Style::default(),
                empty_text: None,
                empty_text_style: Style::default(),
                activate_on_click: true,
                focusable: true,
                tab_stop: true,
                on_focus: None,
                on_blur: None,
                on_select: None,
                on_activate: None,
                on_ctrl_activate: None,
                host_drag: None,
                on_context_menu: None,
                on_toggle: None,
                keymap: TreeKeymap::default(),
                focus_policy: None,
                focus_key: None,
                indent_style: IndentStyle::None,
                indent_guide_style: Style::default(),
                indent_gradient: None,
                selection_full_width: false,
                unselected_symbol: None,
                key_interceptor: None,
                indent_guide_start_depth: 1,
            },
        }
    }

    /// A tree with multiple top-level nodes and no artificial parent row.
    pub fn forest(roots: impl IntoIterator<Item = TreeNode>) -> Self {
        let mut tree = Self::new(TreeNode::new("").expanded(true).children(roots));
        tree.props.forest = true;
        tree
    }

    /// Resolve expansion exclusively from node `expanded` values on each update.
    /// Use with `on_toggle` when the application owns expansion by stable data identity.
    pub fn controlled_expansion(mut self, controlled: bool) -> Self {
        self.props.controlled_expansion = controlled;
        self
    }

    /// Whether activating an expandable row also toggles it. Default true.
    /// Disclosure clicks and expansion keys remain independent.
    pub fn toggle_on_activate(mut self, toggle: bool) -> Self {
        self.props.toggle_on_activate = toggle;
        self
    }

    /// A paint effect over a selectable or collapsible composed row while hovered,
    /// including interactive descendants.
    pub fn item_hover_effect(mut self, effect: Option<crate::style::VisualEffect>) -> Self {
        self.props.item_hover_effect = effect;
        self
    }

    /// Receive hover changes for composed rows, including inert headers.
    pub fn on_hover(mut self, callback: Callback<TreeHoverEvent>) -> Self {
        self.props.on_hover = Some(callback);
        self
    }

    /// Receive pointer movement over composed rows.
    pub fn on_pointer_move(mut self, callback: Callback<TreeEvent>) -> Self {
        self.props.on_pointer_move = Some(callback);
        self
    }

    /// Receive viewport metadata for composed rows.
    pub fn on_viewport_change(
        mut self,
        callback: Callback<crate::widgets::ScrollViewportEvent>,
    ) -> Self {
        self.props.on_viewport_change = Some(callback);
        self
    }

    /// Set style of indentation guides.
    pub fn indent_style(mut self, style: IndentStyle) -> Self {
        self.props.indent_style = style;
        self
    }

    /// Set style for indent guides.
    pub fn indent_guide_style(mut self, style: Style) -> Self {
        self.props.indent_guide_style = style;
        self
    }

    /// Set the first non-root depth that renders indentation guides (default 1).
    pub fn indent_guide_start_depth(mut self, depth: usize) -> Self {
        self.props.indent_guide_start_depth = depth.max(1);
        self
    }

    /// Set a depth-based gradient for indentation guides.
    pub fn indent_gradient(mut self, gradient: ColorGradient) -> Self {
        self.props.indent_gradient = Some(gradient);
        self
    }

    /// Set whether the highlight should span the full width of the tree.
    pub fn selection_full_width(mut self, full_width: bool) -> Self {
        self.props.selection_full_width = full_width;
        self
    }

    /// Set symbol for unselected items.
    pub fn unselected_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.props.unselected_symbol = symbol.map(Into::into);
        self
    }

    /// Set vertical gap between rows.
    pub fn gap(mut self, gap: u16) -> Self {
        self.props.gap = gap;
        self
    }

    /// Set the selected visible row index.
    ///
    /// Pass `None` to clear the selection highlight (no current row). Bare
    /// integers still work via `From<T> for Option<T>` (`tree.selected(0)`).
    /// Leaving this unset keeps the tree uncontrolled with internal selection.
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.props.selected = Some(selected.into());
        self
    }

    /// Control by ID across the entire forest. Hidden, absent and ambiguous
    /// IDs have no current row. An explicit `None` also overrides `selected`.
    pub fn selected_id(mut self, id: impl Into<Option<crate::ItemId>>) -> Self {
        self.props.selected_id = Some(id.into());
        self
    }

    /// Force scroll to make the selected item visible on next render.
    pub fn force_scroll_to_selected(mut self, force: bool) -> Self {
        self.props.force_scroll_to_selected = force;
        self
    }

    /// Cells each level of depth adds in front of a row (default 2). Guides fill them. Zero puts
    /// every level in one column.
    pub fn indent(mut self, cells: u16) -> Self {
        self.props.indent = cells;
        self
    }

    /// Blank cells after the guides and arrow column, before a row's icon or content (default 1).
    ///
    /// A row with nothing in front of it, such as a root while arrows are hidden, gets no gap.
    /// Zero is allowed.
    pub fn content_gap(mut self, gap: u16) -> Self {
        self.props.content_gap = gap;
        self
    }

    /// Show the arrow column: expand/collapse arrows on parents, and the same width on every
    /// other row so labels line up (default true). Hidden, children hang beneath their parent's
    /// icon or label, and a click on an expandable row expands or collapses it.
    pub fn show_arrows(mut self, show: bool) -> Self {
        self.props.show_arrows = show;
        self
    }

    /// Arrow on an expanded row (default `▼`).
    pub fn expanded_arrow(mut self, arrow: impl Into<Arc<str>>) -> Self {
        self.props.expanded_arrow = arrow.into();
        self
    }

    /// Arrow on a collapsed row (default `▶`).
    pub fn collapsed_arrow(mut self, arrow: impl Into<Arc<str>>) -> Self {
        self.props.collapsed_arrow = arrow.into();
        self
    }

    /// Glyph in the arrow column of a leaf, a row with nothing to expand. `None` (default) leaves
    /// the column to the guides. An [`AlwaysOpen`](TreeExpansionMode::AlwaysOpen) row is a
    /// parent, not a leaf: it shows no arrow and keeps its junction.
    pub fn leaf_arrow(mut self, arrow: Option<impl Into<Arc<str>>>) -> Self {
        self.props.leaf_arrow = arrow.map(Into::into);
        self
    }

    /// Style of the arrows. [`TreeNode::arrow_style`] overrides it for one row.
    pub fn arrow_style(mut self, style: Style) -> Self {
        self.props.arrow_style = style;
        self
    }

    /// Show row icons from [`TreeNode::icon`] (default true). Once any row has one, every row
    /// keeps the icon column so labels line up.
    pub fn show_icons(mut self, show: bool) -> Self {
        self.props.show_icons = show;
        self
    }

    /// Cells of the icon column (default 1). Icons are clipped to it.
    pub fn icon_width(mut self, cells: u16) -> Self {
        self.props.icon_width = cells;
        self
    }

    /// Blank cells between the icon column and the row's content (default 1).
    pub fn icon_gap(mut self, gap: u16) -> Self {
        self.props.icon_gap = gap;
        self
    }

    /// Set base style for the list.
    pub fn style(mut self, style: Style) -> Self {
        self.props.style = style;
        self
    }

    /// Set hover style for the list.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.props.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed hover style for the list.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.props.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed hover style for the list.
    pub fn inherit_hover_style(mut self) -> Self {
        self.props.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.hover_style = slot;
        self
    }

    /// Set item hover style. Inert composed rows do not receive hover styling.
    pub fn item_hover_style(mut self, style: Style) -> Self {
        self.props.item_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed item-hover style.
    pub fn extend_item_hover_style(mut self, style: Style) -> Self {
        self.props.item_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed item-hover style.
    pub fn inherit_item_hover_style(mut self) -> Self {
        self.props.item_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set item-hover style slot directly for composite forwarding.
    pub fn item_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.item_hover_style = slot;
        self
    }

    /// Set highlight style for the selected row.
    pub fn selection_style(mut self, style: Style) -> Self {
        self.props.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed highlight style for the selected row.
    pub fn extend_selection_style(mut self, style: Style) -> Self {
        self.props.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed highlight style for the selected row.
    pub fn inherit_selection_style(mut self) -> Self {
        self.props.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set selection style slot directly for composite forwarding.
    pub fn selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.selection_style = slot;
        self
    }

    /// Set highlight style while the tree is not focused.
    pub fn unfocused_selection_style(mut self, style: Style) -> Self {
        self.props.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed highlight style while the tree is not focused.
    pub fn extend_unfocused_selection_style(mut self, style: Style) -> Self {
        self.props.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed highlight style while the tree is not focused.
    pub fn inherit_unfocused_selection_style(mut self) -> Self {
        self.props.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set unfocused-selection style slot directly for composite forwarding.
    pub fn unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.unfocused_selection_style = slot;
        self
    }

    /// Set highlight symbol.
    pub fn selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.props.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set highlight symbol style.
    pub fn selection_symbol_style(mut self, style: Option<Style>) -> Self {
        self.props.selection_symbol_style = style;
        self
    }

    /// Set highlight symbol style while the tree is not focused.
    pub fn unfocused_selection_symbol_style(mut self, style: Option<Style>) -> Self {
        self.props.unfocused_selection_symbol_style = style;
        self
    }

    /// Set requested width.
    pub fn width(mut self, width: Length) -> Self {
        self.props.width = width;
        self
    }

    /// Set requested height.
    pub fn height(mut self, height: Length) -> Self {
        self.props.height = height;
        self
    }

    /// Draw a scrollbar.
    pub fn scrollbar(mut self, scrollbar: bool) -> Self {
        self.props.scrollbar = scrollbar;
        self
    }

    /// Set scrollbar configuration.
    pub fn scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.props.scrollbar_config = config;
        self
    }

    /// Configure which keys move selection.
    pub fn scroll_keys(mut self, keys: ScrollKeymap) -> Self {
        self.props.scroll_keys = keys;
        self
    }

    /// Enable mouse wheel scrolling.
    pub fn scroll_wheel(mut self, enabled: bool) -> Self {
        self.props.scroll_wheel = enabled;
        self
    }

    /// Enable "N more" scroll indicators when items are hidden.
    pub fn show_scroll_indicators(mut self, show: bool) -> Self {
        self.props.show_scroll_indicators = show;
        self
    }

    /// Set style for scroll indicators.
    pub fn scroll_indicator_style(mut self, style: Style) -> Self {
        self.props.scroll_indicator_style = style;
        self
    }

    /// Set text to display when the tree is empty.
    pub fn empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.props.empty_text = Some(text.into());
        self
    }

    /// Set style for empty text.
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.props.empty_text_style = style;
        self
    }

    /// Control activation on mouse click.
    pub fn activate_on_click(mut self, activate: bool) -> Self {
        self.props.activate_on_click = activate;
        self
    }

    /// Control whether the tree is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.props.focusable = focusable;
        self
    }

    /// Control whether the tree participates in tab focus traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.props.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the tree gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.props.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the tree loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.props.on_blur = Some(cb);
        self
    }

    /// Set selection callback.
    pub fn on_select(mut self, cb: Callback<TreeEvent>) -> Self {
        self.props.on_select = Some(cb);
        self
    }

    /// Activate an entry with Ctrl+click or Ctrl+Enter, separately from normal activation.
    ///
    /// When set, these gestures invoke this callback instead of `on_activate`. Ordinary
    /// selection callbacks still run for pointer selection.
    pub fn on_ctrl_activate(mut self, cb: Callback<TreeEvent>) -> Self {
        self.props.on_ctrl_activate = Some(cb);
        self
    }

    /// Let the user drag rows out of the app, to other applications.
    ///
    /// When a drag begins on a row, in a host terminal that supports drag and drop (see
    /// [`crate::dnd`]), `offer` decides what it offers from the row's [`TreeEvent`].
    pub fn host_drag(
        mut self,
        offer: impl Fn(&TreeEvent) -> Option<crate::dnd::HostDrag> + 'static,
    ) -> Self {
        self.props.host_drag = Some(types::TreeHostDrag(std::rc::Rc::new(offer)));
        self
    }

    /// Handle a right-button press on a selectable node without changing its selection.
    /// The tree event identifies the node; the mouse event provides the popup anchor.
    pub fn on_context_menu(
        mut self,
        cb: Callback<(TreeEvent, crate::core::event::MouseEvent)>,
    ) -> Self {
        self.props.on_context_menu = Some(cb);
        self
    }

    /// Set activation callback (Enter or click when `activate_on_click` is true).
    pub fn on_activate(mut self, cb: Callback<TreeEvent>) -> Self {
        self.props.on_activate = Some(cb);
        self
    }

    /// Set toggle callback.
    pub fn on_toggle(mut self, cb: Callback<TreeToggleEvent>) -> Self {
        self.props.on_toggle = Some(cb);
        self
    }

    /// Configure keymap for expand/collapse.
    pub fn keymap(mut self, keymap: TreeKeymap) -> Self {
        self.props.keymap = keymap;
        self
    }

    /// Configure focus-aware collapsing for large trees.
    pub fn focus_policy(mut self, policy: FocusAccordion) -> Self {
        self.props.focus_policy = Some(policy);
        self
    }

    /// Assign a stable key to the tree's focusable list node.
    pub fn focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.props.focus_key = Some(key.into());
        self
    }

    /// Set a key interceptor that runs before internal tree key handling.
    ///
    /// If the interceptor returns `true`, the key is consumed and the tree's
    /// built-in expand/collapse handling is skipped.
    pub fn key_interceptor(mut self, handler: crate::callback::KeyHandler) -> Self {
        self.props.key_interceptor = Some(handler);
        self
    }
}

impl From<Tree> for Element {
    fn from(mut tree: Tree) -> Self {
        // Check the whole source, including descendants behind closed branches.
        let mut stack = vec![&tree.props.root];
        let ids = crate::widgets::choice::IdIndex::new(
            "Tree",
            std::iter::from_fn(|| {
                let node = stack.pop()?;
                stack.extend(node.children.iter().rev());
                Some(node.item.id.as_ref())
            }),
        );
        if let Some(selected) = &mut tree.props.selected_id {
            if tree.props.selected.is_some() {
                crate::debug::internal_log!(
                    "Tree: both index and ID control supplied, using ID control"
                );
            }
            if selected.as_ref().is_some_and(|id| ids.get(id).is_none()) {
                *selected = None;
            }
            let mut stack = vec![&mut tree.props.root];
            while let Some(node) = stack.pop() {
                node.item.disabled |= node
                    .item
                    .id
                    .as_ref()
                    .is_some_and(|id| ids.get(id).is_none());
                stack.extend(&mut node.children);
            }
        }
        crate::child(TreeComponent::new, tree.props)
            .semantic_role(crate::automation::SemanticRole::Tree)
    }
}
