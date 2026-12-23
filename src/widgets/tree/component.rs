//! Tree component implementation.

#[path = "rich.rs"]
mod rich;

use std::sync::Arc;

use super::guides::{TreeBranch, TreeGuides};
use super::types::*;
use super::visible::{Expansion, Shape, VisibleRows, same_authored};
use crate::core::component::{Component, Context, Update};
use crate::core::element::{Element, IntoElement};
use crate::style::{Length, Span};
use crate::utils::gradient::ColorGradient;
use crate::widgets::ListItem;
use crate::widgets::list::ListItems;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Default)]
pub(crate) struct TreeState {
    /// Unused while the application controls expansion.
    pub expanded: Rc<Expansion>,
    pub selected: Option<usize>,
    source: Source,
    cache: RefCell<RowCache>,
    /// Rows while the focus policy keeps only the selected branch open.
    squashed: RefCell<(Option<TreePath>, Rc<Expansion>, RowCache)>,
}

/// The nodes with ID control applied.
#[derive(Debug, Default)]
struct Source {
    /// The application's tree, to compare the next one with.
    given: Option<TreeNode>,
    root: Option<TreeNode>,
    /// How many nodes carry each ID, closed branches included.
    ids: FxHashMap<crate::ItemId, usize>,
    duplicates: usize,
}

impl Source {
    /// Follow a new tree. Branches shared with the previous one are not visited.
    fn update(&mut self, old_props: Option<&TreeProps>, props: &TreeProps) {
        let before = self.given.replace(props.root.clone());
        let mut repeated = Vec::new();
        self.count(before.as_ref(), Some(&props.root), &mut repeated);
        for id in repeated.iter().filter(|id| self.ambiguous(Some(id))) {
            crate::debug::internal_log!("Tree: duplicate item ID {id:?}");
        }
        let controlled = props.selected_id.is_some();
        let unchanged = old_props.is_some_and(|old| old.selected_id.is_some() == controlled)
            && before.is_some_and(|before| before == props.root);
        if self.root.is_none() || !unchanged {
            // An ambiguous ID cannot say which row it selects.
            let marked = (controlled && self.duplicates > 0)
                .then(|| props.root.disable(&|id| self.ambiguous(Some(id))))
                .flatten();
            self.root = Some(marked.unwrap_or_else(|| props.root.clone()));
        }
    }

    fn ambiguous(&self, id: Option<&crate::ItemId>) -> bool {
        id.is_some_and(|id| self.ids.get(id).is_some_and(|count| *count > 1))
    }

    fn count(
        &mut self,
        before: Option<&TreeNode>,
        after: Option<&TreeNode>,
        repeated: &mut Vec<crate::ItemId>,
    ) {
        let has_ids = |node: Option<&TreeNode>| node.is_some_and(|node| node.facts().ids);
        if !has_ids(before) && !has_ids(after) {
            return;
        }
        let id = |node: Option<&TreeNode>| node.and_then(|node| node.item.id.clone());
        let (old, new) = (id(before), id(after));
        if old != new {
            if let Some(count) = old.as_ref().and_then(|id| self.ids.get_mut(id)) {
                *count -= 1;
                self.duplicates -= usize::from(*count == 1);
                if *count == 0
                    && let Some(id) = &old
                {
                    self.ids.remove(id);
                }
            }
            if let Some(id) = new {
                let count = self.ids.entry(id.clone()).or_default();
                *count += 1;
                if *count == 2 {
                    self.duplicates += 1;
                    repeated.push(id);
                }
            }
        }
        let empty = TreeBranchNodes::default();
        let old = before.map_or(&empty, |node| &node.children);
        let new = after.map_or(&empty, |node| &node.children);
        if !old.ptr_eq(new) {
            for index in 0..old.len().max(new.len()) {
                self.count(old.get(index), new.get(index), repeated);
            }
        }
    }
}

/// Rows of the last update, reused for branches that stay the same.
#[derive(Debug, Default)]
struct RowCache {
    look: Option<Look>,
    /// The inputs `rows` was built from.
    source: Option<(TreeNode, Option<Rc<Expansion>>)>,
    rows: Option<Rc<VisibleRows>>,
    /// Where the controlled ID was found last.
    selected: usize,
}

/// Settings that change how rows are laid out or drawn.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    forest: bool,
    composed: bool,
    icon_column: bool,
    show_arrows: bool,
    arrows: [Option<Arc<str>>; 3],
    arrow: crate::style::Style,
    indent: u16,
    content_gap: u16,
    indent_style: IndentStyle,
    guide: crate::style::Style,
    gradient: Option<ColorGradient>,
    guide_start: usize,
}

impl Look {
    fn new(props: &TreeProps) -> Self {
        let facts = props.root.facts();
        Self {
            forest: props.forest,
            composed: facts.content,
            icon_column: props.show_icons && facts.icon,
            show_arrows: props.show_arrows,
            arrows: [
                Some(props.expanded_arrow.clone()),
                Some(props.collapsed_arrow.clone()),
                props.leaf_arrow.clone(),
            ],
            arrow: props.arrow_style,
            indent: props.indent,
            content_gap: props.content_gap,
            indent_style: props.indent_style,
            guide: props.indent_guide_style,
            gradient: props.indent_gradient,
            guide_start: props.indent_guide_start_depth,
        }
    }
}

impl RowCache {
    fn rows(
        &mut self,
        root: &TreeNode,
        props: &TreeProps,
        expansion: Option<&Rc<Expansion>>,
    ) -> Rc<VisibleRows> {
        let look = Look::new(props);
        if self.look.as_ref() != Some(&look) {
            *self = Self::default();
        }
        if let (Some((before, open)), Some(rows)) = (&self.source, &self.rows)
            && before.children.ptr_eq(&root.children)
            && before.expanded == root.expanded
            && before.same_row(root)
            && match (open, expansion) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        {
            return rows.clone();
        }
        let shape = Shape {
            composed: look.composed,
            child_gap: &|node, branch| child_gap(node, branch, props),
        };
        let build = |old: Option<&VisibleRows>| {
            VisibleRows::new(root, look.forest, look.icon_column, expansion, shape, old)
        };
        let mut rows = build(self.rows.as_deref());
        // A gradient spreads over the whole depth, so a deeper row recolors every guide.
        if look.gradient.is_some()
            && self
                .rows
                .as_ref()
                .is_some_and(|old| old.max_depth() != rows.max_depth())
        {
            rows = build(None);
        }
        let rows = Rc::new(rows);
        self.look = Some(look);
        self.source = Some((root.clone(), expansion.cloned()));
        self.rows = Some(rows.clone());
        rows
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TreeMsg {
    Select(usize),
    Activate(usize),
    CtrlActivate(usize),
    ContextMenu(usize, crate::core::event::MouseEvent),
    Action(TreeAction),
    Toggle(usize),
    /// A mouse click on a row, beyond its selection and activation.
    Click(usize, Click),
    Hover(usize, bool),
    PointerMove(usize),
}

pub(crate) struct TreeComponent;

impl TreeComponent {
    pub fn new() -> Self {
        Self
    }
}

impl Component for TreeComponent {
    type Message = TreeMsg;
    type Properties = TreeProps;
    type State = TreeState;

    fn create_state(&self, props: &Self::Properties) -> Self::State {
        let mut source = Source::default();
        source.update(None, props);
        TreeState {
            expanded: match props.controlled_expansion {
                true => Rc::default(),
                false => Rc::new(Expansion::authored(&props.root)),
            },
            selected: match props.selected {
                Some(selected) => selected,
                None => Some(0),
            },
            source,
            cache: RefCell::default(),
            squashed: RefCell::default(),
        }
    }

    fn on_props_changed(
        &mut self,
        old_props: &Self::Properties,
        ctx: &mut Context<Self>,
    ) -> Update {
        ctx.state.source.update(Some(old_props), &ctx.props);
        let controlled = ctx.props.controlled_expansion;
        let expansion_changed = old_props.controlled_expansion != controlled
            || !same_authored(&old_props.root, &ctx.props.root);
        if controlled || expansion_changed {
            if !controlled {
                ctx.state.expanded = Rc::new(Expansion::authored(&ctx.props.root));
            }
            sync_selection_from_props(&ctx.props, &mut ctx.state);
            return Update::full();
        }

        if old_props.selected != ctx.props.selected
            || old_props.selected_id != ctx.props.selected_id
            || (ctx.props.selected_id.is_some() && old_props.root != ctx.props.root)
        {
            sync_selection_from_props(&ctx.props, &mut ctx.state);
            return Update::full();
        }

        Update::none()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            TreeMsg::Toggle(index) => rich::toggle(ctx, index),
            TreeMsg::Hover(index, hovered) => rich::hover(ctx, index, hovered),
            TreeMsg::PointerMove(index) => rich::pointer_move(ctx, index),
            TreeMsg::Select(index) => {
                ctx.state.selected = Some(index);
                if let Some(cb) = ctx.props.on_select.as_ref()
                    && let Some(row) = visible_rows(ctx).row(index)
                {
                    cb.emit(row.event(index));
                }
                Update::full()
            }
            TreeMsg::Click(index, click) => match visible_rows(ctx).node(index) {
                Some(node) if click.toggles(node, &ctx.props) => rich::toggle(ctx, index),
                _ => Update::none(),
            },
            TreeMsg::ContextMenu(index, mouse) => {
                if let Some(cb) = &ctx.props.on_context_menu
                    && let Some(row) = visible_rows(ctx).selectable_row(index)
                {
                    cb.emit((row.event(index), mouse));
                }
                Update::none()
            }
            TreeMsg::CtrlActivate(index) => {
                if let Some(cb) = &ctx.props.on_ctrl_activate
                    && let Some(row) = visible_rows(ctx).selectable_row(index)
                {
                    cb.emit(row.event(index));
                }
                Update::none()
            }
            TreeMsg::Activate(index) => {
                let rows = visible_rows(ctx);
                let Some(row) = rows.selectable_row(index) else {
                    return Update::none();
                };

                if let Some(cb) = ctx.props.on_activate.as_ref() {
                    cb.emit(row.event(index));
                }

                if !ctx.props.toggle_on_activate || !row.entry.node.is_collapsible() {
                    return Update::full();
                }

                rich::toggle(ctx, index)
            }
            TreeMsg::Action(action) => rich::action(ctx, action),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let rows = visible_rows(ctx);
        if ctx.props.root.facts().content {
            return rich::view(ctx, &rows);
        }
        let items = rows.items(&|entry| build_item(entry, &ctx.props, rows.max_depth()));
        let list = list(ctx, items, &rows, false);
        let list: Element = match ctx.props.focus_key.clone() {
            Some(key) => list.key(key),
            None => list.into(),
        }
        .semantic_role(crate::automation::SemanticRole::Tree);
        crate::widgets::VStack::new()
            .gap(ctx.props.gap)
            .child(list)
            .into()
    }
}

/// The list a tree renders through, as text rows or composed rows. Gaps before top-level nodes
/// are spacer items, so list positions run ahead of tree rows; `rows` maps one onto the other.
fn list(
    ctx: &Context<TreeComponent>,
    items: ListItems,
    rows: &Rc<VisibleRows>,
    composed: bool,
) -> crate::widgets::List {
    let selected = selected_index(ctx, rows).and_then(|row| rows.position(row));

    let on_select = {
        let rows = rows.clone();
        ctx.link()
            .callback_opt(move |event: crate::widgets::ListEvent| {
                rows.row_at(event.index).map(TreeMsg::Select)
            })
    };
    let on_activate = {
        let rows = rows.clone();
        ctx.link()
            .callback_opt(move |event: crate::widgets::ListEvent| {
                rows.row_at(event.index).map(TreeMsg::Activate)
            })
    };
    let on_item_click = {
        let rows = rows.clone();
        ctx.link()
            .callback_opt(move |event: crate::widgets::ListEvent| {
                let click = Click {
                    mods: event.mods,
                    double: event.clicks == 2,
                };
                rows.row_at(event.index)
                    .map(|row| TreeMsg::Click(row, click))
            })
    };

    let keymap = ctx.props.keymap;
    // Composed rows run the interceptor before navigation themselves.
    let interceptor = ctx.props.key_interceptor.clone().filter(|_| !composed);
    let tree_on_key = ctx
        .link()
        .key_handler(move |key| tree_action_from_key(&key, keymap).map(TreeMsg::Action));
    let on_key = match interceptor {
        Some(interceptor) => crate::callback::KeyHandler::new(move |key| {
            if interceptor.handle(key) {
                true
            } else {
                tree_on_key.handle(key)
            }
        }),
        None => tree_on_key,
    };

    let mut list = crate::widgets::List::new()
        .shared_items(items)
        .selected(selected)
        .style(ctx.props.style)
        .hover_style_slot(ctx.props.hover_style)
        .item_hover_style_slot(ctx.props.item_hover_style)
        .selection_full_width(ctx.props.selection_full_width)
        .unselected_symbol(ctx.props.unselected_symbol.clone())
        .width(ctx.props.width)
        .height(ctx.props.height)
        .force_scroll_to_selected(ctx.props.force_scroll_to_selected)
        .scrollbar(ctx.props.scrollbar)
        .scrollbar_config(ctx.props.scrollbar_config.clone())
        // Disable horizontal VIM keys (h/l) so Tree can use them for expand/collapse
        // while keeping vertical VIM keys (j/k) for navigation
        .scroll_keys(ctx.props.scroll_keys.without_vim_horizontal())
        .scroll_wheel(ctx.props.scroll_wheel)
        .show_scroll_indicators(ctx.props.show_scroll_indicators)
        .scroll_indicator_style(ctx.props.scroll_indicator_style)
        .activate_on_click(ctx.props.activate_on_click)
        .focusable(ctx.props.focusable)
        .tab_stop(ctx.props.tab_stop)
        .on_select(on_select)
        .on_item_click(on_item_click)
        .on_activate(on_activate)
        .on_key(on_key);
    list.exact_selection = ctx.props.selected_id.is_some();
    // The tree already checked its IDs, including the ones in closed branches.
    list.ids_checked = true;
    if let Some(drag) = ctx.props.host_drag.clone() {
        let rows = rows.clone();
        list = list.host_drag(crate::dnd::HostDragItems::new(move |position| {
            let index = rows.row_at(position)?;
            drag.offer(&rows.row(index)?.event(index))
        }));
    }
    if ctx.props.on_hover.is_some() {
        let rows = rows.clone();
        list = list.on_hover(ctx.link().callback_opt(
            move |event: crate::widgets::ListHoverEvent| {
                rows.row_at(event.index)
                    .map(|row| TreeMsg::Hover(row, event.hovered))
            },
        ));
    }
    if ctx.props.on_context_menu.is_some() {
        let rows = rows.clone();
        list = list.on_context_menu(ctx.link().callback_opt(
            move |(event, mouse): (crate::widgets::ListEvent, _)| {
                rows.row_at(event.index)
                    .map(|row| TreeMsg::ContextMenu(row, mouse))
            },
        ));
    }
    if ctx.props.on_ctrl_activate.is_some() {
        let rows = rows.clone();
        list = list.on_ctrl_activate(ctx.link().callback_opt(
            move |event: crate::widgets::ListEvent| {
                rows.row_at(event.index).map(TreeMsg::CtrlActivate)
            },
        ));
    }
    if let Some(cb) = ctx.props.on_focus.clone() {
        list = list.on_focus(cb);
    }
    if let Some(cb) = ctx.props.on_blur.clone() {
        list = list.on_blur(cb);
    }
    list = list
        .selection_style_slot(ctx.props.selection_style)
        .unfocused_selection_style_slot(ctx.props.unfocused_selection_style);

    if let Some(symbol) = ctx.props.selection_symbol.clone() {
        list = list.selection_symbol(Some(symbol));
    }
    if let Some(style) = ctx.props.selection_symbol_style {
        list = list.selection_symbol_style(style);
    }
    if let Some(style) = ctx.props.unfocused_selection_symbol_style {
        list = list.unfocused_selection_symbol_style(style);
    }
    if let Some(text) = ctx.props.empty_text.clone() {
        list = list
            .empty_text(text)
            .empty_text_style(ctx.props.empty_text_style);
    }
    list
}

/// What a row draws: its node and where it sits among the others.
#[derive(Clone, Debug)]
pub(super) struct TreeEntry<'a> {
    pub node: &'a TreeNode,
    pub expanded: bool,
    pub branch: TreeBranch,
    /// The node's own identity, or its place under the nearest ancestor that has one.
    pub identity: u64,
    /// Some node in the tree has an icon, so every row keeps the column icons share.
    pub icon_column: bool,
}

impl TreeEntry<'_> {
    /// The node's item, told apart from other rows even if the application gave it no identity.
    fn item(&self) -> ListItem {
        let item = self.node.item.clone();
        match item.identity() {
            Some(_) => item,
            None => item.identified_by(self.identity),
        }
    }
}

/// A row with the address events report.
pub(super) struct TreeRow<'a> {
    pub path: TreePath,
    pub entry: TreeEntry<'a>,
}

impl TreeRow<'_> {
    fn event(&self, index: usize) -> TreeEvent {
        TreeEvent {
            index,
            path: self.path.clone(),
            id: self.entry.node.item.id.clone(),
        }
    }
}

impl VisibleRows {
    fn selectable(&self, index: usize) -> bool {
        self.node(index)
            .is_some_and(|node| node.item.is_selectable())
    }

    fn selectable_row(&self, index: usize) -> Option<TreeRow<'_>> {
        self.row(index)
            .filter(|row| row.entry.node.item.is_selectable())
    }
}

fn visible_rows(ctx: &Context<TreeComponent>) -> Rc<VisibleRows> {
    let root = ctx.state.source.root.as_ref().unwrap_or(&ctx.props.root);
    let kept = (!ctx.props.controlled_expansion).then_some(&ctx.state.expanded);
    let rows = ctx.state.cache.borrow_mut().rows(root, &ctx.props, kept);
    let Some(policy) = ctx.props.focus_policy.filter(|_| kept.is_some()) else {
        return rows;
    };
    if !ctx.has_focus_within() || ctx.viewport().h >= policy.squash_threshold {
        return rows;
    }
    let Some(row) = selected_index(ctx, &rows).and_then(|index| rows.row(index)) else {
        return rows;
    };
    let mut squashed = ctx.state.squashed.borrow_mut();
    let (path, along, cache) = &mut *squashed;
    if path.as_ref() != Some(&row.path) {
        *along = Rc::new(Expansion::along(row.path.segments()));
        *path = Some(row.path);
    }
    cache.rows(root, &ctx.props, Some(along))
}

/// Reconcile internal selection state with the current props.
///
/// Shared by every `on_props_changed` path so an update that changes several
/// props at once cannot skip part of the sync. Leaving controlled `None` for
/// uncontrolled mode restores a cursor rather than staying blank.
fn sync_selection_from_props(props: &TreeProps, state: &mut TreeState) {
    match props.selected {
        Some(selected) => state.selected = selected,
        None => {
            if state.selected.is_none() {
                state.selected = Some(0);
            }
        }
    }
}

fn selected_index(ctx: &Context<TreeComponent>, rows: &VisibleRows) -> Option<usize> {
    if let Some(id) = &ctx.props.selected_id {
        let id = id.as_ref()?;
        if ctx.state.source.ambiguous(Some(id)) {
            return None;
        }
        let last = ctx.state.cache.borrow().selected;
        let row = rows
            .node(last)
            .filter(|node| node.item.id.as_ref() == Some(id))
            .map(|_| last)
            .or_else(|| rows.find(id))?;
        ctx.state.cache.borrow_mut().selected = row;
        return Some(row);
    }
    let preferred = ctx.props.selected.unwrap_or(ctx.state.selected)?;
    let preferred = preferred.min(rows.len().saturating_sub(1));
    // The nearest selectable row, the later one of two at the same distance.
    (0..rows.len()).find_map(|distance| {
        [
            preferred.checked_add(distance),
            preferred.checked_sub(distance),
        ]
        .into_iter()
        .flatten()
        .find(|&row| rows.selectable(row))
    })
}

/// Children hang beneath their parent's first glyph after its branch: its arrow, or, on a row
/// without an arrow column, its icon or label, one content gap further on. A row with nothing in
/// front of it has no gap, so its children hang beneath its first glyph directly.
fn child_gap(node: &TreeNode, branch: &TreeBranch, props: &TreeProps) -> u16 {
    let arrow = props.show_arrows && node.show_arrow;
    let guides = branch.depth() > 0 && props.indent > 0;
    if arrow || !guides {
        0
    } else {
        props.content_gap
    }
}

/// The gesture behind a click on a row. Text and composed rows read it by the same rules.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Click {
    pub mods: crate::core::event::KeyMods,
    /// The second click of a double-click.
    pub double: bool,
}

impl Click {
    /// Ctrl+click while the tree takes Ctrl activation: that, and nothing else.
    fn ctrl_activates(self, props: &TreeProps) -> bool {
        props.on_ctrl_activate.is_some() && self.mods == crate::core::event::KeyMods::CTRL
    }

    /// Whether the click activates the row.
    fn activates(self, props: &TreeProps) -> bool {
        !self.ctrl_activates(props) && (props.activate_on_click || self.double)
    }

    /// Whether the click should also expand or collapse the row: the row can, it has no arrow to
    /// click, the click is not a Ctrl activation, and its activation does not already toggle it.
    fn toggles(self, node: &TreeNode, props: &TreeProps) -> bool {
        let arrow = props.show_arrows && node.show_arrow;
        let activation_toggles = self.activates(props) && props.toggle_on_activate;
        node.is_collapsible() && !arrow && !self.ctrl_activates(props) && !activation_toggles
    }
}

/// What stands in front of a row's content, left to right: the guides, the arrow column, the
/// content gap, and the icon column with its gap. This is FileTree's row layout; text rows render
/// it as spans and composed rows draw the same cells, with the icon element in its column.
struct Prefix {
    guides: Vec<Span>,
    arrow: Vec<Span>,
    content_gap: u16,
    /// Cells of the icon column and of the gap after it, when the tree shows icons.
    icon: Option<(u16, u16)>,
}

impl Prefix {
    fn width(&self) -> u16 {
        let spans = spans_width(&self.guides) + spans_width(&self.arrow);
        let icon = self.icon.map_or(0, |(width, gap)| width + gap);
        spans.saturating_add(self.content_gap).saturating_add(icon)
    }

    fn into_spans(self) -> Vec<Span> {
        let mut spans = self.guides;
        spans.extend(self.arrow);
        if self.content_gap > 0 {
            spans.push(Span::new(" ".repeat(self.content_gap as usize)));
        }
        if let Some((width, gap)) = self.icon {
            spans.push(Span::new(" ".repeat((width + gap) as usize)));
        }
        spans
    }
}

fn spans_width(spans: &[Span]) -> u16 {
    spans
        .iter()
        .map(|span| span.content.width())
        .sum::<usize>()
        .min(u16::MAX as usize) as u16
}

fn prefix(entry: &TreeEntry<'_>, props: &TreeProps, max_depth: usize) -> Prefix {
    let guides = tree_guides(props);
    let guide_spans = guides.spans(&entry.branch, max_depth);
    let arrow = arrow_spans(entry, props, &guides, max_depth);
    // The gap separates the tree's structure from what the row shows; with nothing in front of
    // the row, there is nothing to separate.
    let structure = spans_width(&guide_spans) + spans_width(&arrow);
    Prefix {
        guides: guide_spans,
        arrow,
        content_gap: if structure > 0 { props.content_gap } else { 0 },
        icon: entry
            .icon_column
            .then_some((props.icon_width, props.icon_gap)),
    }
}

fn prefix_spans(entry: &TreeEntry<'_>, props: &TreeProps, max_depth: usize) -> Vec<Span> {
    prefix(entry, props, max_depth).into_spans()
}

fn build_item(entry: &TreeEntry<'_>, props: &TreeProps, max_depth: usize) -> ListItem {
    let clean_name: String = entry
        .node
        .item
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    let mut spans = prefix_spans(entry, props, max_depth);

    // The tree's own chrome leads the label; everything else about the row is the node's. Gutter,
    // status, and prefix stay columns in front of the indentation, and extra lines move right with
    // the label so they keep reading as part of it.
    let tree_width = spans_width(&spans);
    let mut item = entry.item();
    spans.extend(item.spans);
    item.spans = spans.into();
    item.label_prefix_width = tree_width;
    item.extra_line_indent = item.extra_line_indent.saturating_add(tree_width);
    item.primary_max_label_width = item
        .primary_max_label_width
        .map(|width| width.saturating_add(tree_width));
    item.with_semantic(crate::widgets::list::ListItemSemantic {
        role: Some(crate::automation::SemanticRole::TreeItem),
        name: (!clean_name.is_empty()).then(|| Arc::from(clean_name)),
        description: None,
        expanded: entry.node.is_collapsible().then_some(entry.expanded),
        checked: None,
        level: Some(entry.branch.depth.saturating_add(1)),
    })
}

/// Cells of the arrow column: the widest arrow.
fn arrow_column_width(props: &TreeProps) -> u16 {
    props
        .expanded_arrow
        .width()
        .max(props.collapsed_arrow.width())
        .max(props.leaf_arrow.as_deref().unwrap_or("").width())
        .min(u16::MAX as usize) as u16
}

/// The arrow column of one row: its arrow, the leaf arrow, or unused cells the branch guide runs
/// through. Every row keeps the column while arrows show, so sibling labels line up.
fn arrow_spans(
    entry: &TreeEntry<'_>,
    props: &TreeProps,
    guides: &TreeGuides,
    max_depth: usize,
) -> Vec<Span> {
    if !props.show_arrows || !entry.node.show_arrow {
        return Vec::new();
    }
    let width = arrow_column_width(props);
    // An always-open row is a parent that shows no arrow, not a leaf: `leaf_arrow` is not its glyph.
    let arrow = match (
        entry.node.expansion_mode,
        entry.node.is_collapsible(),
        entry.expanded,
    ) {
        (TreeExpansionMode::AlwaysOpen, ..) => "",
        (_, true, true) => props.expanded_arrow.as_ref(),
        (_, true, false) => props.collapsed_arrow.as_ref(),
        (_, false, _) => props.leaf_arrow.as_deref().unwrap_or(""),
    };
    if arrow.is_empty() {
        let unused = guides.arrow_placeholder_spans(&entry.branch, max_depth, width);
        // An always-open row has no arrow to show where its children start: the branch running
        // through its column turns down to meet them instead.
        if entry.expanded && !entry.node.children.is_empty() {
            return branch_down(unused);
        }
        return unused;
    }
    vec![
        Span::new(arrow).style(entry.node.arrow_style.unwrap_or(props.arrow_style)),
        Span::new(" ".repeat((width as usize).saturating_sub(arrow.width()))),
    ]
}

/// Turn a branch that runs through an unused arrow column down into the children beneath it.
fn branch_down(mut spans: Vec<Span>) -> Vec<Span> {
    if let Some(first) = spans.first_mut()
        && let Some(rest) = first.content.strip_prefix('─')
    {
        first.content = format!("┬{rest}").into();
    }
    spans
}

/// The prefix of a row's extra lines, `width` cells wide: the guides continue, and where the
/// row's children hang, a guide carries down from the row to meet them.
fn continuation_spans(
    entry: &TreeEntry<'_>,
    props: &TreeProps,
    max_depth: usize,
    width: u16,
) -> Vec<Span> {
    let guides = tree_guides(props);
    let mut spans = guides.continuation_spans(&entry.branch, max_depth);
    let mut used = spans_width(&spans);
    let depth = entry.branch.depth() + 1;
    let hangs = entry.expanded
        && !entry.node.children.is_empty()
        && props.indent > 0
        && !matches!(props.indent_style, IndentStyle::None)
        && depth >= props.indent_guide_start_depth.max(1);
    if hangs {
        let at = guides.width(&entry.branch) + child_gap(entry.node, &entry.branch, props);
        if at >= used && at < width {
            spans.push(Span::new(" ".repeat((at - used) as usize)));
            spans.push(Span::new("│").style(guides.style_at(depth, max_depth)));
            used = at + 1;
        }
    }
    if used < width {
        spans.push(Span::new(" ".repeat((width - used) as usize)));
    }
    spans
}

fn tree_guides(props: &TreeProps) -> TreeGuides {
    let mut guides = TreeGuides::new(props.indent_style)
        .indent(props.indent)
        .guide_style(props.indent_guide_style)
        .start_depth(props.indent_guide_start_depth);
    if let Some(gradient) = props.indent_gradient {
        guides = guides.gradient(gradient);
    }
    guides
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Style;
    use crate::widgets::{ListItemGutter, ListItemLine};

    /// A tree row is its node's `ListItem` with the tree's indentation in front of the label.
    /// Nothing else about the item may be lost on the way: gutter, status, and prefix stay columns
    /// in front of the indentation, and extra lines and label width limits move right with the
    /// label.
    #[test]
    fn build_item_preserves_the_node_item_around_the_indentation() {
        let source = ListItem::new("Node")
            .status_symbol("!")
            .gutter(ListItemGutter::text("●"))
            .gutter_line(1)
            .prefix("2 ")
            .prefix_style(Style::new().bold())
            .extra_line_indent(4)
            .primary_wrap_label(true)
            .primary_wrap_description(true)
            .primary_max_label_width(3)
            .primary_max_description_width(4)
            .symbol_line(1)
            .line(
                ListItemLine::new("extra")
                    .wrap_label(true)
                    .max_label_width(2),
            );
        let leaf = TreeNode::new(source.clone());
        let props = crate::widgets::Tree::new(leaf.clone())
            .show_arrows(false)
            .content_gap(0)
            .indent_style(IndentStyle::Branch)
            .props;
        let entry = TreeEntry {
            node: &leaf,
            expanded: false,
            identity: 0,
            branch: TreeBranch::root().child(true),
            icon_column: false,
        };

        let out = build_item(&entry, &props, 1);

        let content: Vec<&str> = out.spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(content, vec!["└", "─", "Node"]);
        assert_eq!(out.status, source.status);
        assert_eq!(out.gutter, source.gutter);
        assert_eq!(out.gutter_line, 1);
        assert_eq!(out.prefix, source.prefix);
        assert_eq!(out.prefix_style, source.prefix_style);
        assert_eq!(out.extra_line_indent, 4 + 2);
        assert!(out.primary_wrap_label);
        assert!(out.primary_wrap_description);
        assert_eq!(out.primary_max_label_width, Some(3 + 2));
        assert_eq!(out.primary_max_description_width, Some(4));
        assert_eq!(out.symbol_line, 1);
        assert_eq!(out.extra_lines, source.extra_lines);
    }

    #[test]
    fn build_item_keeps_primary_description_fitting() {
        let root = TreeNode::new(
            ListItem::new("branch")
                .description("feat/some-long-name")
                .primary_description_truncation(crate::widgets::ListTruncation::Start)
                .primary_description_gap(3),
        );
        let props = crate::widgets::Tree::new(root.clone())
            .show_arrows(false)
            .props;
        let entry = TreeEntry {
            node: &root,
            expanded: false,
            identity: 0,
            branch: TreeBranch {
                depth: 0,
                last_child: true,
                continued: Vec::new(),
                level_gaps: Vec::new(),
            },
            icon_column: false,
        };

        let out = build_item(&entry, &props, 0);

        assert_eq!(
            out.primary_description_truncation,
            crate::widgets::ListTruncation::Start
        );
        assert_eq!(out.primary_description_gap, 3);
    }

    #[test]
    fn selected_prop_controls_inner_list_selection() {
        let root = TreeNode::new("root")
            .expanded(true)
            .child(TreeNode::new("a"))
            .child(TreeNode::new("b"));
        let props = crate::widgets::Tree::new(root).selected(2).props;
        let component = TreeComponent::new();
        let state = component.create_state(&props);

        assert_eq!(state.selected, Some(2));
    }

    #[test]
    fn activation_collapses_an_expandable_node_without_children() {
        let root = TreeNode::new("empty")
            .expanded(true)
            .expansion_mode(TreeExpansionMode::Collapsible);
        let tree = crate::widgets::Tree::new(root);
        let mut backend = crate::TestBackend::new_with_props(TreeComponent::new(), tree.props);

        assert!(backend.state().expanded.is_open(&[]));
        backend
            .dispatch(TreeMsg::Activate(0))
            .expect("activate empty expandable node");

        assert!(!backend.state().expanded.is_open(&[]));
    }

    /// Render a `Tree` through the real component and report the selection the
    /// inner `List` ended up with.
    fn inner_list_selection(tree: crate::widgets::Tree) -> Option<usize> {
        let mut backend =
            crate::TestBackend::new_with_props(TreeComponent::new(), tree.props.clone());
        backend.set_viewport(crate::style::Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 10,
        });
        backend.render();

        let snapshot = backend.capture_ui_snapshot();
        snapshot
            .widgets
            .iter()
            .find(|w| w.kind == crate::ui_snapshot::UiWidgetKind::List)
            .expect("tree renders an inner list")
            .selected_index
    }

    fn sample_tree() -> TreeNode {
        TreeNode::new("root")
            .expanded(true)
            .child(TreeNode::new("a"))
            .child(TreeNode::new("b"))
    }

    #[test]
    fn selected_none_suppresses_inner_list_highlight() {
        // Baseline: the controlled prop reaches the inner list.
        assert_eq!(
            inner_list_selection(crate::widgets::Tree::new(sample_tree()).selected(1)),
            Some(1)
        );

        // selected(None) clears the highlight.
        assert_eq!(
            inner_list_selection(
                crate::widgets::Tree::new(sample_tree())
                    .selected(1)
                    .selected(None)
            ),
            None
        );
    }

    #[test]
    fn a_duplicate_id_is_disabled_without_copying_other_branches() {
        let branch = |name: &'static str, ids: [usize; 2]| {
            TreeNode::new(name).children(ids.map(|id| TreeNode::new("leaf").id(id)))
        };
        let props = crate::widgets::Tree::forest([branch("a", [1, 2]), branch("b", [3, 3])])
            .selected_id(crate::ItemId::from(1usize))
            .props;
        let mut source = Source::default();
        source.update(None, &props);
        let root = source.root.clone().unwrap();
        assert!(
            root.children[0]
                .children
                .ptr_eq(&props.root.children[0].children)
        );
        assert!(root.children[1].children.iter().all(|n| n.item.disabled));

        let next = crate::widgets::Tree::forest(props.root.children.iter().cloned())
            .selected_id(crate::ItemId::from(2usize))
            .props;
        source.update(Some(&props), &next);
        assert!(source.root.unwrap().children.ptr_eq(&root.children));
    }

    #[test]
    fn leaving_selected_none_restores_a_cursor_even_when_expansion_also_changed() {
        // Both branches of on_props_changed must run the same sync; the
        // expansion branch used to skip the restore and leave the tree blank.
        let mut state = TreeState::default();

        let cleared = crate::widgets::Tree::new(sample_tree())
            .selected(None)
            .props;
        sync_selection_from_props(&cleared, &mut state);
        assert_eq!(state.selected, None);

        let restored = crate::widgets::Tree::new(sample_tree()).props;
        sync_selection_from_props(&restored, &mut state);
        assert_eq!(state.selected, Some(0));
    }

    #[test]
    fn selected_none_survives_a_select_message() {
        let tree = crate::widgets::Tree::new(sample_tree()).selected(None);
        let mut backend =
            crate::TestBackend::new_with_props(TreeComponent::new(), tree.props.clone());
        backend.set_viewport(crate::style::Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 10,
        });
        backend.render();

        // The inner list may still adopt and emit a selection; controlled
        // selected(None) must keep the highlight suppressed until updated.
        backend
            .dispatch(TreeMsg::Select(2))
            .expect("dispatch tree select");
        backend.render();

        assert_eq!(backend.state().selected, Some(2));

        let snapshot = backend.capture_ui_snapshot();
        let list = snapshot
            .widgets
            .iter()
            .find(|w| w.kind == crate::ui_snapshot::UiWidgetKind::List)
            .expect("tree renders an inner list");
        assert_eq!(list.selected_index, None);
    }

    #[test]
    fn reserved_columns_do_not_change_the_guide_geometry() {
        for style in [
            IndentStyle::None,
            IndentStyle::Line,
            IndentStyle::LineCapped,
            IndentStyle::LineCappedRounded,
            IndentStyle::Branch,
            IndentStyle::BranchRounded,
        ] {
            for indent in [0, 1, 3] {
                let child = TreeNode::new("leaf");
                let props = crate::widgets::Tree::new(child.clone())
                    .indent(indent)
                    .indent_style(style)
                    .props;
                let branch = TreeBranch::root().child(true);
                let entry = TreeEntry {
                    node: &child,
                    expanded: false,
                    identity: 0,
                    branch: branch.clone(),
                    icon_column: false,
                };
                let item = build_item(&entry, &props, 1);
                let actual: String = item
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                let guides = TreeGuides::new(style).indent(indent);
                let prefix: String = guides
                    .spans(&branch, 1)
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                let fill = if indent > 0
                    && matches!(style, IndentStyle::Branch | IndentStyle::BranchRounded)
                {
                    "─ "
                } else {
                    "  "
                };
                assert_eq!(actual, format!("{prefix}{fill}leaf"));
                assert_eq!(item.label_prefix_width, indent + 2);
            }
        }
    }

    #[test]
    fn nested_headings_hang_their_children_beneath_their_label() {
        let heading = |label| {
            TreeNode::new(label)
                .expansion_mode(TreeExpansionMode::AlwaysOpen)
                .show_arrow(false)
        };
        let props = crate::widgets::Tree::new(
            heading("root")
                .child(heading("group").child(heading("nested").child(TreeNode::new("leaf")))),
        )
        .indent_style(IndentStyle::Branch)
        .content_gap(3)
        .props;
        let rows =
            |props: &TreeProps| RowCache::default().rows(&props.root, props, Some(&Rc::default()));
        let nested = rows(&props);
        let entries: Vec<_> = (0..nested.len())
            .filter_map(|index| Some(nested.row(index)?.entry))
            .collect();
        let prefixes: Vec<String> = entries
            .iter()
            .map(|entry| {
                prefix_spans(entry, &props, 3)
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        // Without an arrow column, each heading's children hang beneath its label, one content
        // gap after its branch, so every level steps by the indent and the gap.
        assert_eq!(prefixes, ["", "└─   ", "     └─   ", "          └──   "]);
        let props = crate::widgets::Tree::new(
            TreeNode::new("root")
                .expansion_mode(TreeExpansionMode::AlwaysOpen)
                .child(
                    TreeNode::new("group")
                        .expansion_mode(TreeExpansionMode::AlwaysOpen)
                        .child(TreeNode::new("leaf")),
                ),
        )
        .indent_style(IndentStyle::Branch)
        .content_gap(3)
        .props;
        let shown = rows(&props);
        let prefixes: Vec<String> = (0..shown.len())
            .filter_map(|index| Some(shown.row(index)?.entry))
            .map(|entry| {
                prefix_spans(&entry, &props, 2)
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        assert_eq!(
            prefixes,
            ["    ", "└─┬   ", "  └──   "],
            "every row keeps its arrow column, a root's blank, and an always-open row turns its branch down into its children"
        );
        for entry in &entries {
            let guides = tree_guides(&props);
            let first: String = guides
                .spans(&entry.branch, 3)
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let continuation: String = guides
                .continuation_spans(&entry.branch, 3)
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            assert_eq!(first.width(), guides.width(&entry.branch) as usize);
            assert_eq!(continuation.width(), first.width());
        }
    }
}
