//! Composed rows use the same tree model and selection events as text rows.
use super::*;
use crate::callback::Link;
use crate::core::event::{KeyMods, MouseRegionEvent};
use crate::widgets::list::ElementSlot;
use crate::widgets::list::composed::{ComposedListProps, RowRenderer, RowView, text_row};
use crate::widgets::{HStack, MouseRegion, ScrollKeymap, Text, VStack};

pub(super) fn toggle(ctx: &mut Context<TreeComponent>, index: usize) -> Update {
    let rows = visible_rows(ctx);
    let Some(row) = rows.row(index) else {
        return Update::none();
    };
    if row.entry.node.item.disabled || !row.entry.node.is_collapsible() {
        return Update::none();
    }
    let expanded = if ctx.props.controlled_expansion {
        !row.entry.expanded
    } else {
        Rc::make_mut(&mut ctx.state.expanded).toggle(row.path.segments())
    };
    if let Some(cb) = &ctx.props.on_toggle {
        cb.emit(TreeToggleEvent {
            id: row.entry.node.item.id.clone(),
            index,
            path: row.path,
            expanded,
        });
    }
    Update::full()
}

pub(super) fn hover(ctx: &mut Context<TreeComponent>, index: usize, hovered: bool) -> Update {
    if let Some(cb) = &ctx.props.on_hover
        && let Some(row) = visible_rows(ctx).row(index)
    {
        cb.emit(TreeHoverEvent {
            id: row.entry.node.item.id.clone(),
            index,
            path: row.path,
            hovered,
        });
    }
    Update::none()
}

pub(super) fn pointer_move(ctx: &Context<TreeComponent>, index: usize) -> Update {
    if let Some(cb) = &ctx.props.on_pointer_move
        && let Some(row) = visible_rows(ctx).row(index)
    {
        cb.emit(row.event(index));
    }
    Update::none()
}

pub(super) fn action(ctx: &mut Context<TreeComponent>, action: TreeAction) -> Update {
    let rows = visible_rows(ctx);
    let Some(index) = selected_index(ctx, &rows) else {
        return Update::none();
    };
    let Some(row) = rows.selectable_row(index) else {
        return Update::none();
    };
    if should_toggle(&row.entry, action) {
        return toggle(ctx, index);
    }
    let next = match action {
        TreeAction::Expand if row.entry.expanded => {
            (index + 1..=index + rows.rows_below(index)).find(|&below| rows.selectable(below))
        }
        TreeAction::Collapse => row
            .path
            .segments()
            .split_last()
            .and_then(|(_, parent)| rows.row_of(parent))
            .filter(|&parent| rows.selectable(parent)),
        _ => None,
    };
    next.map(|index| select(ctx, index))
        .unwrap_or_else(Update::none)
}

fn should_toggle(entry: &TreeEntry<'_>, action: TreeAction) -> bool {
    matches!(
        (action, entry.expanded, entry.node.is_collapsible()),
        (TreeAction::Toggle, _, true)
            | (TreeAction::Expand, false, true)
            | (TreeAction::Collapse, true, true)
    )
}

fn select(ctx: &mut Context<TreeComponent>, index: usize) -> Update {
    ctx.state.selected = Some(index);
    if let Some(cb) = &ctx.props.on_select
        && let Some(row) = visible_rows(ctx).row(index)
    {
        cb.emit(row.event(index));
    }
    Update::full()
}

/// A composed row's item: the node's, keyed by its path unless the node has a key of its own, so
/// a row keeps its widgets' state as rows above it expand and collapse.
fn item(row: &TreeRow<'_>) -> ListItem {
    let entry = &row.entry;
    let mut item = entry.node.item.clone();
    if item.key.is_none() {
        item.key = Some(format!("tree-path-{:?}", row.path.segments()).into());
    }
    let name = item.plain_content();
    item.with_semantic(crate::widgets::list::ListItemSemantic {
        role: Some(crate::automation::SemanticRole::TreeItem),
        level: Some(entry.branch.depth.saturating_add(1)),
        expanded: entry.node.is_collapsible().then_some(entry.expanded),
        name: (!name.is_empty()).then(|| Arc::from(name)),
        ..Default::default()
    })
}

/// Composed rows render through the list's composed-row engine, which owns selection, hover,
/// clicks, and navigation. The tree adds its guides, arrows, and icons in front of each row.
pub(super) fn view(ctx: &Context<TreeComponent>, rows: &Rc<VisibleRows>) -> Element {
    let mut items = Vec::with_capacity(rows.len());
    let mut parts: Vec<Option<Rc<RowParts>>> = Vec::with_capacity(rows.len());
    let mut hoverable = Vec::with_capacity(rows.len());
    let mut index = 0;
    rows.for_each(|spacers, row| {
        for _ in 0..spacers {
            items.push(
                ListItem::spacer()
                    .content(Text::new(""))
                    .content_height(row.entry.node.gap_before),
            );
            parts.push(None);
            hoverable.push(false);
        }
        items.push(item(&row));
        parts.push(Some(Rc::new(RowParts::new(
            ctx,
            &row.entry,
            index,
            rows.max_depth(),
        ))));
        hoverable.push(row_interactive(&row.entry));
        index += 1;
    });
    let list = list(ctx, items.into_iter().collect(), rows, true);
    let parts: Rc<[Option<Rc<RowParts>>]> = parts.into();
    let link = ctx.link().clone();
    let ctrl = ctx.props.on_ctrl_activate.is_some();
    let mut props = ComposedListProps::new(list);
    props.render = Some(RowRenderer::new(move |row: RowView<'_>| {
        match parts.get(row.index).cloned().flatten() {
            Some(parts) => parts.render(&row, &link, ctrl),
            None => text_row(row.item),
        }
    }));
    props.hoverable = Some(hoverable.into());
    props.hover_effect = ctx.props.item_hover_effect.clone();
    props.on_viewport_change = ctx.props.on_viewport_change.clone();
    props.key_interceptor = ctx.props.key_interceptor.clone();
    props.focus_key = ctx.props.focus_key.clone();
    props.gap = ctx.props.gap;
    if ctx.props.on_pointer_move.is_some() {
        let rows = rows.clone();
        props.on_pointer_move = Some(
            ctx.link()
                .callback_opt(move |position| rows.row_at(position).map(TreeMsg::PointerMove)),
        );
    }
    props
        .into_element()
        .semantic_role(crate::automation::SemanticRole::Tree)
}

/// What stands in front of a composed row's content, resolved when the tree renders. Hover and
/// selection arrive later, with the row.
struct RowParts {
    index: usize,
    prefix: Prefix,
    collapsible: bool,
    selectable: bool,
    icon: Option<ElementSlot>,
    leading: Option<ElementSlot>,
    /// The prefix of each extra line.
    continuation: Vec<Span>,
}

impl RowParts {
    fn new(
        ctx: &Context<TreeComponent>,
        entry: &TreeEntry<'_>,
        index: usize,
        max_depth: usize,
    ) -> Self {
        let prefix = prefix(entry, &ctx.props, max_depth);
        let continuation = continuation_spans(entry, &ctx.props, max_depth, prefix.width());
        Self {
            index,
            prefix,
            collapsible: entry.node.is_collapsible() && !entry.node.item.disabled,
            selectable: entry.node.item.is_selectable(),
            icon: entry.node.icon.clone(),
            leading: entry.node.leading.clone(),
            continuation,
        }
    }

    fn render(&self, row: &RowView<'_>, link: &Link<TreeMsg>, ctrl: bool) -> Element {
        let content = row
            .item
            .content
            .as_ref()
            .map(|content| content.element())
            .unwrap_or_else(|| text_row(row.item));
        let height = row.item.line_count().min(u16::MAX as usize) as u16;
        if height == 0 {
            // A collapsed row draws nothing, but keeps its content mounted at the row's width.
            let mut row = HStack::new().gap(0).height(Length::Px(0));
            if let Some(leading) = &self.leading {
                row = row.child(leading.element());
            }
            return row
                .child(
                    VStack::new()
                        .gap(0)
                        .width(Length::Px(0))
                        .height(Length::Px(0)),
                )
                .child(content)
                .into();
        }
        let (style, hovered) = (row.style, row.hovered);
        let prefix = &self.prefix;
        let blank =
            |cells: u16| chrome(vec![Span::new(" ".repeat(cells as usize))], style, hovered);

        let mut first = HStack::new().gap(0).height(Length::Px(1)).child(chrome(
            prefix.guides.clone(),
            style,
            hovered,
        ));
        if !prefix.arrow.is_empty() {
            let arrow = chrome(prefix.arrow.clone(), style, hovered);
            first = if self.collapsible {
                first.child(self.arrow_toggle(arrow, link, ctrl))
            } else {
                first.child(arrow)
            };
        }
        if prefix.content_gap > 0 {
            first = first.child(blank(prefix.content_gap));
        }
        if let Some((icon_width, icon_gap)) = prefix.icon {
            let mut cell = HStack::new()
                .gap(0)
                .width(Length::Px(icon_width))
                .height(Length::Px(1));
            if let Some(icon) = &self.icon {
                cell = cell.child(icon.element());
            }
            first = first.child(cell);
            if icon_gap > 0 {
                first = first.child(blank(icon_gap));
            }
        }

        let mut column = VStack::new()
            .gap(0)
            .width(Length::Px(prefix.width()))
            .height(Length::Px(height))
            .child(first);
        for _ in 1..height {
            column = column.child(chrome(self.continuation.clone(), style, hovered));
        }
        let mut row_el = HStack::new().gap(0).height(Length::Px(height));
        if let Some(leading) = &self.leading {
            row_el = row_el.child(leading.element());
        }
        row_el.child(column).child(content).into()
    }

    /// The arrow of a collapsible row toggles it; with Ctrl activation, a Ctrl+click activates it.
    fn arrow_toggle(&self, arrow: Element, link: &Link<TreeMsg>, ctrl: bool) -> Element {
        let (index, selectable) = (self.index, self.selectable);
        let link = link.clone();
        MouseRegion::new()
            .child(arrow)
            .on_click(crate::callback::Callback::new(
                move |mouse: MouseRegionEvent| {
                    if ctrl && mouse.mods == KeyMods::CTRL {
                        if selectable {
                            link.send(TreeMsg::Select(index));
                        }
                        link.send(TreeMsg::CtrlActivate(index));
                    } else {
                        link.send(TreeMsg::Toggle(index));
                    }
                },
            ))
            .into()
    }
}

/// Hover adjusts chrome contrast without recoloring guides on selected or active rows alone.
/// The list is a noninteractive text line; the enclosing row owns all input.
fn chrome(spans: Vec<crate::style::Span>, style: crate::style::Style, hovered: bool) -> Element {
    if !hovered {
        return Text::from_spans(spans).height(Length::Px(1)).into();
    }
    crate::widgets::List::new()
        .items([crate::widgets::ListItem::from_spans(spans)])
        .selected(0)
        .selection_style(style)
        .unfocused_selection_style(style)
        .hover_style(crate::style::Style::default())
        .item_hover_style(crate::style::Style::default())
        .focusable(false)
        .tab_stop(false)
        .symbol_column(false)
        .scroll_wheel(false)
        .scroll_keys(ScrollKeymap::NONE)
        .width(Length::Auto)
        .height(Length::Px(1))
        .into()
}

fn row_interactive(entry: &TreeEntry<'_>) -> bool {
    !entry.node.item.disabled && (entry.node.item.is_selectable() || entry.node.is_collapsible())
}
